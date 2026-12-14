//! The one function that decides: the four rules, in order.
//!
//! Split from `auth.rs` by cluster.

use super::{ApprovalState, Ctx, Decision, DenyReason, Subject, ToolCall, Transport};

/// Decide whether `tool` may be used in `ctx` (design §4.3).
///
/// The rules, in order:
///
/// 1. [`Subject::Owner`] → [`Decision::Allow`]. The owner is the install token, never the transport,
///    so an expired grant or a pending approval does not constrain an owner.
/// 2. A remote transport ([`Transport::Relay`], [`Transport::Console`]) requires a grant that covers
///    the tool and has not expired; without one the call is denied. The grant authorizes on every
///    transport — it is the owner's permission — and the transport only decides what an absent grant
///    means: `NoGrant` for a remote call, the default deny for a loopback one. The three
///    control-plane verbs are admitted before the grant's coverage is asked, after anonymity and
///    expiry: the gate groups work, so a credential that predates `txn.*` still begins and ends one.
/// 3. A destructive tool → [`Decision::Ask`], unless the grant says `auto_for_destructive` or the
///    approval is already [`ApprovalState::Granted`]. A live grant that matches the tool but neither
///    covers destruction is exactly the case a human is asked about.
/// 4. Everything else → [`Decision::Deny`]; an [`Subject::Anonymous`] caller is denied before any
///    grant is considered.
///
/// An expired or non-matching grant is a denial, not something to ask about: asking would offer a
/// human a decision the grant already answered.
pub fn authorize(ctx: &Ctx<'_>, tool: &ToolCall) -> Decision {
    // Rule 1 — the owner, whatever the grant says (or does not say).
    if matches!(ctx.subject, Subject::Owner) {
        return Decision::Allow;
    }

    // Rule 4's explicit half — anonymity is not a weaker identity; it is no identity at all.
    if matches!(ctx.subject, Subject::Anonymous) {
        return Decision::Deny {
            reason: DenyReason::Anonymous,
        };
    }

    // Rule 2 — a grant that covers the tool and has not expired.
    let Some(grant) = ctx.grant else {
        return Decision::Deny {
            reason: match ctx.transport {
                Transport::Relay | Transport::Console => DenyReason::NoGrant,
                Transport::Loopback => DenyReason::DefaultDeny,
            },
        };
    };
    if grant.is_expired(ctx.now_ms) {
        return Decision::Deny {
            reason: DenyReason::GrantExpired {
                expires_at_ms: grant.expires_at_ms,
                now_ms: ctx.now_ms,
            },
        };
    }
    if !grant.covers(tool) {
        return Decision::Deny {
            reason: DenyReason::ToolNotCovered {
                tool: tool.name.clone(),
            },
        };
    }

    // Rule 3 — destruction asks once. The grant's `auto` is the owner's standing answer; a
    // `Granted` approval is the answer to this call. `Pending` is not an answer yet, so it asks
    // again rather than pretending the call is authorized.
    if !tool.destructive || grant.auto_for_destructive {
        return Decision::Allow;
    }
    match ctx.approval {
        ApprovalState::Granted { .. } => Decision::Allow,
        ApprovalState::NotRequired | ApprovalState::Pending => Decision::Ask {
            prompt: format!("'{}' is destructive and needs approval", tool.name),
        },
    }
}
