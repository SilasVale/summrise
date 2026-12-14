//! What the gate answers with: the typed refusal and the three-way decision.
//!
//! Split from `auth.rs` by cluster.

use std::fmt;

/// Why a call was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyReason {
    /// The subject is [`Subject::Anonymous`]; no grant can authorize it.
    Anonymous,
    /// A remote transport carried no grant at all.
    NoGrant,
    /// The presented grant is at or past its expiry.
    GrantExpired {
        /// The grant's expiry, in Unix milliseconds.
        expires_at_ms: i64,
        /// The instant the decision was asked at.
        now_ms: i64,
    },
    /// The grant is live but no pattern covers the tool.
    ToolNotCovered {
        /// The refused tool's name.
        tool: String,
    },
    /// No rule allowed the call — the loopback default.
    DefaultDeny,
}

impl fmt::Display for DenyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DenyReason::Anonymous => write!(f, "the caller is anonymous; a grant is required"),
            DenyReason::NoGrant => {
                write!(f, "a remote call requires a grant, and none was presented")
            }
            DenyReason::GrantExpired {
                expires_at_ms,
                now_ms,
            } => write!(
                f,
                "the grant expired at {expires_at_ms} ms; the decision was asked at {now_ms} ms"
            ),
            DenyReason::ToolNotCovered { tool } => {
                write!(f, "the grant does not cover '{tool}'")
            }
            DenyReason::DefaultDeny => write!(f, "no rule allows this call"),
        }
    }
}

/// What a caller may do with a tool.
///
/// A value, not a boolean with a note: every surface renders one of these three, so a client that
/// receives [`Decision::Ask`] does not have to guess whether it may retry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The call may proceed.
    Allow,
    /// The call needs a human's answer first.
    Ask {
        /// The question to show, worded once here so every surface asks it the same way.
        prompt: String,
    },
    /// The call may not proceed.
    Deny {
        /// Why, in a form the console can render without matching English.
        reason: DenyReason,
    },
}
