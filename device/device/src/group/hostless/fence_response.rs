//! Local API responses for the operator-facing fence routes.
//!
//! `epoch_bump_response` is the shared shape for the epoch-bump, compact and policy proposals.
//! `tokens_revoked_notice` adds the consequence the caller must act on: applying a policy or epoch
//! fence advances `token_epoch` and drops every live fleet token (long-lived DSH tokens and
//! outstanding QR invite tokens included), so the page/CLI must re-issue an invite/QR or reconnect
//! DSH. These live here rather than in `node.rs` so the node stays under its monolith-ratchet cap.

use serde_json::{json, Value};

/// The proposal document shared by `POST /api/group/epoch/bump`, `/compact` and `/policy`.
pub(super) fn epoch_bump_response(result: Value) -> Value {
    let proposal = result.get("proposal").cloned().unwrap_or(Value::Null);
    let applied = result
        .get("applied")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    json!({
        "proposal_id": proposal.get("proposal_id"),
        "kind": proposal.get("kind"),
        "state": if applied { "applied" } else { proposal.get("state").and_then(Value::as_str).unwrap_or("pending_signatures") },
        "required_signers": proposal.get("required_signers"),
        "collected_signers": proposal.get("collected_signers"),
        "missing_signers": proposal.get("missing_signers"),
        "token_epoch": proposal.get("token_epoch"),
        "proposal": proposal,
        "applied": applied,
    })
}

/// The policy/epoch fence response, plus the consequence the operator needs to act on: applying
/// the fence advances `token_epoch` and drops every live fleet token. Long-lived DSH tokens and
/// outstanding QR invite tokens both stop working, so the page/CLI caller must re-issue an
/// invite/QR or reconnect DSH. `tokens_revoked` is true only once the fence is applied; a pending
/// proposal still warns that applying it will revoke them.
pub(super) fn tokens_revoked_notice(result: Value) -> Value {
    let mut response = epoch_bump_response(result);
    let applied = response
        .get("applied")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    response["tokens_revoked"] = json!(applied);
    response["revokes_fleet_tokens"] = json!(true);
    response["warning"] = json!(
        "this fence advances token_epoch and revokes every existing fleet token when it is applied \
         (including long-lived DSH tokens and QR invite tokens); re-issue an invite/QR or reconnect \
         DSH afterward"
    );
    response
}
