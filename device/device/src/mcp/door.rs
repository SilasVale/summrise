//! The door a call arrived through: the arrival kinds and the caller that carries one.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    Loopback,
    Panel,
    Console,
    Mesh,
}

impl Arrival {
    /// The value the audit line carries.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Arrival::Loopback => "loopback",
            Arrival::Panel => "panel",
            Arrival::Console => "console",
            Arrival::Mesh => "mesh",
        }
    }

    /// How `core`'s authorization reads this arrival.
    pub(super) fn transport(self) -> Transport {
        match self {
            // The panel is this machine's operator, exactly as the install-token surface is.
            Arrival::Loopback | Arrival::Panel => Transport::Loopback,
            Arrival::Console => Transport::Console,
            // A mesh peer is remote however it was reached, so an absent grant is `NoGrant` rather
            // than the loopback default deny.
            Arrival::Mesh => Transport::Relay,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Caller<'a> {
    Owner,
    Granted {
        grant: &'a ConsoleGrant,
        arrival: Arrival,
        peer: Option<&'a str>,
        trace: Option<&'a str>,
    },
    // The variant lands before the console's frame format switches to it (both must ship
    // together); until then only the test constructs it.
    #[allow(dead_code)]
    Console {
        token_id: &'a str,
        scopes: &'a [String],
        allow_destructive: bool,
        arrival: Arrival,
        trace: Option<&'a str>,
    },
    /// A verified portable principal; the id is used only for the `Ctx` subject, never in audit.
    Principal {
        principal: &'a crate::principal::AdmittedPrincipal,
        arrival: Arrival,
        trace: Option<&'a str>,
    },
}

impl<'a> Caller<'a> {
    /// The door this call arrived through, derived once and carried through the whole call.
    ///
    /// It is attribution only (decision §3.1): no rule asks it for permission. The direct `/mcp`
    /// door is [`Caller::Owner`], so a client that presents the install token is `install`, not a
    /// token id the wire never carried; the console's own name for the operator is the `console`
    /// door, and every other console identity is the token whose record id it carries. A grant's
    /// arrival is the door (`grant` through the console, `mesh` from a peer).
    pub(super) fn holder(self) -> Holder {
        match self {
            Caller::Owner => Holder::install(),
            Caller::Granted { arrival, .. } => Holder {
                kind: match arrival {
                    Arrival::Mesh => HolderKind::Mesh,
                    Arrival::Loopback | Arrival::Panel | Arrival::Console => HolderKind::Grant,
                },
                token_id: None,
            },
            Caller::Console { token_id, .. } => {
                if token_id == "operator" {
                    Holder {
                        kind: HolderKind::Console,
                        token_id: Some("operator".to_owned()),
                    }
                } else {
                    Holder {
                        kind: HolderKind::Token,
                        token_id: Some(token_id.to_owned()),
                    }
                }
            }
            Caller::Principal { arrival, .. } => Holder {
                kind: match arrival {
                    Arrival::Mesh => HolderKind::Mesh,
                    Arrival::Loopback | Arrival::Panel | Arrival::Console => HolderKind::Grant,
                },
                token_id: None,
            },
        }
    }

    /// How this caller's call arrived.
    pub(super) fn arrival(self) -> Arrival {
        match self {
            Caller::Owner => Arrival::Loopback,
            Caller::Granted { arrival, .. } => arrival,
            Caller::Console { arrival, .. } => arrival,
            Caller::Principal { arrival, .. } => arrival,
        }
    }

    /// The calling channel's pinned public key in hex, when the wire authenticates one.
    pub(super) fn peer(self) -> Option<&'a str> {
        match self {
            Caller::Owner => None,
            Caller::Granted { peer, .. } => peer,
            Caller::Console { .. } => None,
            Caller::Principal { .. } => None,
        }
    }

    /// The `trace.call` the sending console minted for this exchange, when it sent one.
    pub(super) fn trace(self) -> Option<&'a str> {
        match self {
            Caller::Owner => None,
            Caller::Granted { trace, .. } => trace,
            Caller::Console { trace, .. } => trace,
            Caller::Principal { trace, .. } => trace,
        }
    }

    /// What the journal's `subject` says the call came from: the token record when a token proved
    /// it, the wire otherwise. The id is the audit line's `token_id`, never the `srm_` secret.
    pub(super) fn subject(self) -> Option<Value> {
        match self {
            Caller::Owner => Some(serde_json::json!({ "door": "loopback" })),
            Caller::Granted { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
            Caller::Console { token_id, .. } => Some(serde_json::json!({ "token": token_id })),
            Caller::Principal { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
        }
    }
}
