//! Target-side admission for one direct `mcp.call` frame (design §6.5).
//!
//! Every check is fail-closed and runs before execution; the order is deliberately structural →
//! identity → authority → work:
//!
//! 1. caller id equals the mesh-authenticated peer (anti-spoof);
//! 2. the frame targets this device only (never forwards);
//! 3. group id and epoch match the current canonical view (`stale_epoch` otherwise);
//! 4. the caller is a current canonical member (every call, page and token);
//! 5. the door and credential kind agree (page grant ⇔ page door, fleet token ⇔ fleet door);
//! 6. the page grant or fleet token verifies against the canonical snapshot;
//! 7. scope / exact tool / destructive policy;
//! 8. the holder identity is derived from verified material (O9 boundary).
//!
//! Nothing here consults the host or the network; the caller's epoch proof merge happens in the
//! target hook before this function so admission itself is pure and deterministic.

use serde_json::Value;

use crate::group::fence;

use super::frame::{
    is_fleet_token_shape, is_lower_hex, token_hash, DirectCallParams, DirectCredential, Door,
    GrantScope, PageGrant, ReplayCache, ReplayRefusal, CLOCK_SKEW_MS, MAX_EPOCH_PROOF_RECORDS,
    SHORT_HEX_LEN,
};
use super::{DirectError, DirectHold, DirectStateView};

/// Everything admission reads: the canonical view snapshot, the grant replay cache and the
/// target's clock. The hook resolves/proves the view before calling.
pub struct AdmissionContext<'a> {
    pub view: &'a DirectStateView,
    pub replay: &'a ReplayCache,
    pub now_ms: u64,
}

/// One fully admitted call, ready to execute locally. Contains no bearer or grant signature.
#[derive(Debug)]
pub struct AdmittedCall {
    pub request: Value,
    pub method: String,
    pub tool: Option<String>,
    /// The verified holder identity (O9): page holder or token + caller.
    pub hold: DirectHold,
    /// `"page_grant"` or `"fleet_token"` (never a secret).
    pub credential_kind: &'static str,
    /// The credential's audit id: the holder id for a page grant, the token record id for a
    /// fleet token. Never the bearer or the grant signature.
    pub credential_id: String,
    /// The matched token record id (fleet door only).
    pub token_id: Option<String>,
    pub caller_device_id: String,
    pub door: Door,
    /// Whether the execution context consents to destructive tools (already combined with the
    /// group policy and the credential's own flag).
    pub allow_destructive: bool,
    /// The tool scope passed to the execution context (`Caller::Console.scopes`).
    pub scope: Vec<String>,
    /// For a fleet-token `tools/list`, the catalogue filter (the token's tool allowlist).
    pub tool_list_filter: Option<Vec<String>>,
    pub trace: String,
    /// Best-effort session/transaction hints from the request arguments (audit/refusal rows).
    pub session_hint: Option<String>,
    pub txn_hint: Option<String>,
}

fn invalid(message: impl Into<String>) -> DirectError {
    DirectError::new("invalid_request", message)
}

fn not_a_member() -> DirectError {
    DirectError::new(
        "not_a_member",
        "this machine is not a current member of the group, or the caller is not a member",
    )
}

/// A stale-epoch refusal where the caller is behind the target (caller must sync).
fn stale_epoch() -> DirectError {
    DirectError::new(
        "stale_epoch",
        "this machine's group state is behind the target's; sync this device's group state and retry",
    )
    .with_cause("caller_behind")
}

/// A stale-epoch refusal where the caller is ahead of the target (target must sync/retry; review
/// R5: the caller must not be told to sync itself when it is the machine that is ahead).
fn stale_epoch_target_behind() -> DirectError {
    DirectError::new(
        "stale_epoch",
        "the target's group state is behind the caller's; sync or refresh the target and retry",
    )
    .with_cause("target_behind")
}

fn invalid_grant(message: impl Into<String>) -> DirectError {
    DirectError::new("invalid_grant", message)
}

fn invalid_token() -> DirectError {
    DirectError::new(
        "invalid_token",
        "the fleet token is not valid for this group and target",
    )
}

/// Shape-check one JSON-RPC request body and return `(method, tool)`. The caller already rejects
/// notifications and malformed bodies before dialing; the target re-checks so a direct peer cannot
/// smuggle a different shape past admission.
fn request_shape(request: &Value) -> Result<(String, Option<String>), DirectError> {
    let object = request
        .as_object()
        .ok_or_else(|| invalid("request must be one JSON-RPC 2.0 request object"))?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("request must be a JSON-RPC 2.0 request"));
    }
    if object.get("id").is_none() {
        return Err(invalid(
            "a notification carries no response; mcp.call requires a request id",
        ));
    }
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .filter(|method| !method.is_empty() && method.chars().count() <= 64)
        .ok_or_else(|| invalid("request must carry a method"))?
        .to_owned();
    if method.chars().any(char::is_control) {
        return Err(invalid("the request method is malformed"));
    }
    // The target is named only in the frame's `target`; an in-body selector is refused so a call
    // can never be re-routed or chained to a second device.
    if request
        .pointer("/params/arguments/device")
        .is_some_and(|value| !value.is_null())
    {
        return Err(DirectError::new(
            "device_in_wrapper",
            "name the target only in the mcp.call target field; params.arguments.device is refused",
        ));
    }
    if method == "tools/call" {
        let name = request
            .pointer("/params/name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| invalid("tools/call requires params.name"))?;
        if name.chars().count() > 128 || name.chars().any(char::is_control) {
            return Err(invalid("the tool name is malformed"));
        }
        if let Some(arguments) = request.pointer("/params/arguments") {
            if !arguments.is_object() && !arguments.is_null() {
                return Err(invalid("tools/call params.arguments must be an object"));
            }
        }
        return Ok((method, Some(name.to_owned())));
    }
    Ok((method, None))
}

fn argument_hint(request: &Value, keys: &[&str]) -> Option<String> {
    let arguments = request.pointer("/params/arguments")?.as_object()?;
    for key in keys {
        if let Some(text) = arguments.get(*key).and_then(Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() && trimmed.chars().count() <= 128 {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Best-effort session hint for a group call's audit row.
///
/// `txn.begin` names its session in `session`, while the terminal capability's
/// `terminal.write`/`read`/`resize`/`close`/`goal`/`screen` tools name it in `id` (the registry's
/// `session_arg` map is the one source of that fact). Without `id`, those target audit rows came
/// out with `session_id: null` even though the call acted on a known session; `terminal.create`
/// is the separate case whose new id is read from the answer.
fn session_hint_for(tool: Option<&str>, request: &Value) -> Option<String> {
    let mut keys: Vec<&str> = Vec::new();
    if let Some(key) = tool.and_then(summrise_core::registry::session_arg) {
        keys.push(key);
    }
    keys.extend(["session", "session_id"]);
    argument_hint(request, &keys)
}

/// Steps that must hold before any epoch/proof work runs: the authenticated peer is the caller
/// (no spoof), this device is the sole target (no forwarding/second hop), and the caller is a
/// member of the target's group view. Membership precedes the epoch comparison so a non-member
/// never learns whether the target is ahead or behind and cannot trigger a proof merge
/// (anti-oracle, review R7).
pub(super) fn admit_membership(
    peer: &str,
    params: &DirectCallParams,
    view: &DirectStateView,
) -> Result<(), DirectError> {
    // 1. The authenticated peer is the caller; the frame's caller id must agree. A spoof is
    //    refused generically (no identity oracle).
    if params.caller_device_id != peer {
        return Err(not_a_member());
    }

    // 2. A direct call targets this device only. There is no forwarding and no second hop.
    if params.target != view.this_device_id {
        return Err(DirectError::new(
            "unknown_device",
            "that machine is not the target of this direct call",
        ));
    }

    // 3. Group and caller membership (member-only on every door, page or token).
    if params.group_id != view.group_id || !view.is_member(peer) {
        return Err(not_a_member());
    }
    Ok(())
}

/// Admit one parsed `mcp.call` frame against `ctx.view`. `peer` is the mesh-authenticated caller
/// device id from the transport, never a frame claim.
pub fn admit_target(
    peer: &str,
    params: &DirectCallParams,
    ctx: &AdmissionContext<'_>,
) -> Result<AdmittedCall, DirectError> {
    let view = ctx.view;

    // 1-3. Caller identity, sole target and group membership (also checked before proof handling
    //      in the target's `mcp_call`; repeated here on the post-merge view).
    admit_membership(peer, params, view)?;

    // 4. Epoch. A bare epoch number never raises the target's epoch; the caller must attach a
    //    canonical proof the node verified before admission (the hook merges it first).
    if params.epoch != view.epoch {
        return Err(if params.epoch > view.epoch {
            stale_epoch_target_behind()
        } else {
            stale_epoch()
        });
    }

    // 5. Door / credential kind separation, then 6-7. credential and scope checks.
    let admitted = match (&params.door, &params.credential) {
        (Door::Page, DirectCredential::PageGrant { grant }) => {
            admit_page_grant(peer, params, grant, ctx)?
        }
        (Door::Fleet, DirectCredential::FleetToken { token }) => {
            admit_fleet_token(peer, params, token, ctx)?
        }
        // A page grant on the fleet door or a fleet token on the page door. Neither ever opens
        // the other door; an unknown kind is a credential error, not a malformed request.
        (_, _) => {
            return Err(DirectError::new(
                "unsupported_credential",
                "this credential is not accepted on this MCP door",
            ))
        }
    };
    Ok(admitted)
}

fn admit_page_grant(
    peer: &str,
    params: &DirectCallParams,
    grant: &PageGrant,
    ctx: &AdmissionContext<'_>,
) -> Result<AdmittedCall, DirectError> {
    let view = ctx.view;
    let (method, tool) = request_shape(&params.request)?;

    // Bindings: the grant is for this group, this caller and this target only.
    if grant.group_id != view.group_id
        || grant.caller != peer
        || grant.target != view.this_device_id
    {
        return Err(invalid_grant(
            "the page grant is not bound to this group, caller and target",
        ));
    }
    // An old-epoch grant is the page's one `stale_epoch` signal: refresh/sync, never loop.
    // Direction: a grant ahead of the target means the target is behind; an older one means the
    // caller/its page must refresh.
    if grant.target_epoch != view.epoch {
        return Err(if grant.target_epoch > view.epoch {
            stale_epoch_target_behind()
        } else {
            stale_epoch()
        });
    }
    // Bounded clock skew for issue and expiry. A grant is valid strictly before its expiry plus
    // the skew allowance; an issue time too far in the future is refused.
    if grant.iat_ms > ctx.now_ms.saturating_add(CLOCK_SKEW_MS) {
        return Err(invalid_grant(
            "the page grant issue time is outside the allowed clock skew",
        ));
    }
    if ctx.now_ms > grant.exp_ms.saturating_add(CLOCK_SKEW_MS) {
        return Err(invalid_grant("the page grant has expired"));
    }
    // The signature is by the caller device's mesh key (the peer id the transport authenticated).
    if !super::frame::verify_page_grant_signature(grant) {
        return Err(invalid_grant("the page grant signature does not verify"));
    }

    // Scope and exact tool.
    match grant.scope {
        GrantScope::Page => {
            if method != "tools/call" {
                return Err(invalid_grant(
                    "a page-scope grant covers one exact tools/call only",
                ));
            }
            let requested = tool
                .as_deref()
                .ok_or_else(|| invalid_grant("the request names no tool"))?;
            if grant.tool.as_deref() != Some(requested) {
                return Err(DirectError::new(
                    "tool_not_permitted",
                    "the page grant was issued for a different tool",
                ));
            }
            if summrise_core::registry::tool(requested).is_none() {
                return Err(DirectError::new(
                    "tool_not_permitted",
                    "this tool is not available through group page calls",
                ));
            }
        }
        GrantScope::ToolsList => {
            if method != "tools/list" || grant.tool.is_some() {
                return Err(invalid_grant(
                    "a tools_list grant covers the catalogue listing only",
                ));
            }
        }
    }

    // Destructive consent: the grant must carry it and the group policy must allow members to
    // use it. Unknown tools are treated as destructive (fail closed); page grants only ever
    // cover registry tools, whose flag is declared in the one registry table.
    let destructive = tool
        .as_deref()
        .map(|name| summrise_core::registry::is_destructive(name).unwrap_or(true))
        .unwrap_or(false);
    if destructive && !(grant.allow_destructive && view.snapshot.policy.allow_member_destructive) {
        return Err(DirectError::new(
            "destructive_not_permitted",
            "destructive tools are not permitted for this page call",
        ));
    }

    // Single-use nonce: a captured grant replays at most once and is refused by the bounded cache.
    match ctx.replay.check_and_insert(
        peer,
        &view.this_device_id,
        &grant.jti,
        grant.exp_ms.saturating_add(CLOCK_SKEW_MS),
        ctx.now_ms,
    ) {
        Ok(()) => {}
        Err(ReplayRefusal::Replay) => {
            return Err(invalid_grant("this page grant nonce was already used"));
        }
        Err(ReplayRefusal::Full) => {
            return Err(DirectError::retry(
                "rate_limited",
                "too many live page grants are being verified; retry shortly",
                1_000,
            ));
        }
    }

    let hold = DirectHold::page(peer, grant.page_holder.clone());
    let credential_id = hold.holder_id();
    let allow_destructive =
        grant.allow_destructive && view.snapshot.policy.allow_member_destructive;
    Ok(AdmittedCall {
        session_hint: session_hint_for(tool.as_deref(), &params.request),
        txn_hint: argument_hint(&params.request, &["txn", "txn_id"]),
        request: params.request.clone(),
        method,
        tool: tool.clone(),
        hold,
        credential_kind: "page_grant",
        credential_id,
        token_id: None,
        caller_device_id: peer.to_owned(),
        door: Door::Page,
        allow_destructive,
        scope: tool.into_iter().collect(),
        tool_list_filter: None,
        trace: params.trace.clone(),
    })
}

fn admit_fleet_token(
    peer: &str,
    params: &DirectCallParams,
    token: &str,
    ctx: &AdmissionContext<'_>,
) -> Result<AdmittedCall, DirectError> {
    let view = ctx.view;
    let (method, tool) = request_shape(&params.request)?;

    if !is_fleet_token_shape(token) {
        return Err(invalid_token());
    }
    let hash = token_hash(token);
    // The canonical snapshot is the only authority: match by hash, never by a frame-supplied id.
    // R12: at the same canonical epoch a matching revocation tombstone is a genuinely revoked
    // token (`invalid_token`, re-mint advice); a hash with no record and no tombstone is most
    // likely a mint this target has not synced yet — a distinct retryable `token_not_synced` so
    // the caller advises syncing the target instead of looping on re-mint. A foreign/forged token
    // gets the same closed not-synced refusal and message (no token oracle).
    let Some(record) = view
        .snapshot
        .tokens
        .iter()
        .find(|record| record.token_hash == hash)
    else {
        if view
            .snapshot
            .revocations
            .iter()
            .any(|revocation| revocation.token_hash == hash)
        {
            return Err(invalid_token());
        }
        return Err(DirectError::retry(
            "token_not_synced",
            "this target has no record of that fleet token yet: it may not have synced the token mint, or the token is not valid for this target; sync the target and retry",
            1_000,
        ));
    };
    // A revocation tombstone for this id or hash (canonical invariants keep them disjoint; the
    // check is defense in depth) is the same closed refusal as unknown.
    if view
        .snapshot
        .revocations
        .iter()
        .any(|revocation| revocation.token_id == record.id || revocation.token_hash == hash)
    {
        return Err(invalid_token());
    }
    if let Some(expires_at_ms) = record.expires_at_ms {
        if expires_at_ms <= ctx.now_ms {
            return Err(invalid_token());
        }
    }
    // Token epoch is coupled to the canonical epoch: a fence/epoch bump invalidates old tokens.
    // This is a genuinely stale mint (re-mint advice), not a target-behind epoch disagreement.
    if record.epoch != view.epoch {
        return Err(DirectError::new(
            "stale_epoch",
            "the fleet token was minted for an older group epoch; re-mint it",
        )
        .with_cause("token_stale"));
    }
    // Scope is an explicit non-empty device list, never a wildcard.
    if record.device_ids.is_empty()
        || !record
            .device_ids
            .iter()
            .any(|device| device == &view.this_device_id)
    {
        return Err(DirectError::new(
            "device_not_permitted",
            "the fleet token does not include this target machine",
        ));
    }

    // Tool coverage: exact names and the core's pattern rule (`permits`); control-plane verbs
    // are always allowed by the same rule the device's own authorization uses.
    let mut tool_list_filter = None;
    if method == "tools/call" {
        let requested = tool
            .as_deref()
            .ok_or_else(|| invalid("tools/call requires params.name"))?;
        if !summrise_core::auth::permits(&record.tools, requested) {
            return Err(DirectError::new(
                "tool_not_permitted",
                "this tool is not in the fleet token's scope",
            ));
        }
        // Fleet tokens keep their own per-token destructive consent (D8/D11): the group's
        // `member_page_destructive` policy narrows *member page* grants (`admit_page_grant`
        // below), not a token's standing consent. A token that carries `allow_destructive`
        // reaches the target with that value; one that does not carries
        // `allow_destructive = false` and the target's authorization answers Ask (on a
        // no-approval workbench that Ask fails fast `approval_unavailable`). Fail closed for
        // plugin tools whose destructiveness the registry cannot classify (`None`): only a
        // registry tool known to be non-destructive (`Some(false)`) is silently admitted here.
        if summrise_core::registry::is_destructive(requested).is_none()
            && !view.snapshot.policy.allow_member_destructive
        {
            return Err(DirectError::new(
                "destructive_not_permitted",
                "this group's policy does not permit unclassified plugin tools on this target",
            ));
        }
    } else if method == "tools/list" {
        tool_list_filter = Some(record.tools.clone());
    }

    let hold = DirectHold::token(record.id.clone(), peer);
    let allow_destructive = record.allow_destructive;
    Ok(AdmittedCall {
        session_hint: session_hint_for(tool.as_deref(), &params.request),
        txn_hint: argument_hint(&params.request, &["txn", "txn_id"]),
        request: params.request.clone(),
        method,
        tool,
        hold,
        credential_kind: "fleet_token",
        credential_id: record.id.clone(),
        token_id: Some(record.id.clone()),
        caller_device_id: peer.to_owned(),
        door: Door::Fleet,
        allow_destructive,
        scope: record.tools.clone(),
        tool_list_filter,
        trace: params.trace.clone(),
    })
}

/// Extract the bounded audit hints from an epoch-proof frame: verify shape and parse through the
/// slice-1 record codec; the node's ledger is the only verifier of signatures/quorum.
/// Parse the caller-supplied epoch-proof array up to [`MAX_EPOCH_PROOF_RECORDS`]. Order and
/// contents are untrusted here: the target's `mcp_call` requires strictly increasing generation
/// order, refuses unordered or duplicate-generation proofs before any skip/merge, and never
/// infers a no-op from caller order (review R8).
pub fn parse_epoch_proof(proof: &[Value]) -> Result<Vec<fence::FenceRecord>, DirectError> {
    if proof.is_empty() || proof.len() > MAX_EPOCH_PROOF_RECORDS {
        return Err(stale_epoch());
    }
    let mut records = Vec::with_capacity(proof.len());
    for value in proof {
        let record: fence::FenceRecord =
            serde_json::from_value(value.clone()).map_err(|_| stale_epoch())?;
        records.push(record);
    }
    Ok(records)
}

/// Validate the frame's trace shape (used by the target hook before admission).
pub fn valid_trace(trace: &str) -> bool {
    is_lower_hex(trace, SHORT_HEX_LEN)
}
