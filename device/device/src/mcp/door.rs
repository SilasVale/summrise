//! The door a call arrived through: the arrival kinds and the caller that carries one.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    Loopback,
    Panel,
    Mesh,
}

impl Arrival {
    /// The value the audit line carries.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Arrival::Loopback => "loopback",
            Arrival::Panel => "panel",
            Arrival::Mesh => "mesh",
        }
    }

    /// How `core`'s authorization reads this arrival.
    pub(super) fn transport(self) -> Transport {
        match self {
            // The panel is this machine's operator, exactly as the install-token surface is.
            Arrival::Loopback | Arrival::Panel => Transport::Loopback,
            // A mesh peer is remote however it was reached, so an absent grant is `NoGrant` rather
            // than the loopback default deny.
            Arrival::Mesh => Transport::Relay,
        }
    }
}

/// The audit facts one authenticated caller carries (O9).
///
/// Every field is safe to write to `events.jsonl`: ids and closed kinds, never a bearer, a grant
/// signature, a nonce or a payload. `holder_id` is the stable O9 identity (`page:<caller>:<page>`
/// or `token:<id>:<caller>` for hostless calls, the legacy identity otherwise); `token_id` keeps
/// its legacy meaning (the permanent token's record id, when one authenticated the call).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CredentialFacts {
    pub(super) holder_kind: &'static str,
    pub(super) holder_id: String,
    pub(super) caller_device_id: Option<String>,
    pub(super) credential_kind: &'static str,
    pub(super) credential_id: String,
    pub(super) token_id: Option<String>,
    pub(super) scope: &'static str,
}

/// Parse a hostless holder identity out of the composite token id the direct path passes as
/// `Caller::Console.token_id` (slice 3's first cut).
///
/// `page:<caller_device_id>:<page_holder>` becomes a [`HolderKind::Page`] holder and
/// `token:<token_id>:<caller_device_id>` a hostless [`HolderKind::Token`] holder. Both keep the
/// whole composite string as their stable identity, so a legacy token record id (which never
/// starts with `page:` or `token:`) and a page holder can never collide. Anything that does not
/// parse as a composite is left to the legacy mapping.
fn parse_direct_holder(token_id: &str) -> Option<Holder> {
    if let Some(rest) = token_id.strip_prefix("page:") {
        let (caller, page_holder) = rest.rsplit_once(':')?;
        if caller.is_empty() || page_holder.is_empty() {
            return None;
        }
        return Some(Holder::page(caller, page_holder));
    }
    if let Some(rest) = token_id.strip_prefix("token:") {
        let (record_id, caller) = rest.rsplit_once(':')?;
        if record_id.is_empty() || caller.is_empty() {
            return None;
        }
        return Some(Holder::direct_token(record_id, caller));
    }
    None
}

#[derive(Clone, Copy)]
pub(crate) enum Caller<'a> {
    Owner,
    /// The local page's own raw JSON-RPC door (`POST /api/local/mcp`): the person at this
    /// machine, bound to [`Holder::panel`] and the `panel` audit identity. Page calls never
    /// auto-create an AI task and carry no AI client attribution.
    Panel,
    Granted {
        grant: &'a ConsoleGrant,
        arrival: Arrival,
        peer: Option<&'a str>,
        trace: Option<&'a str>,
    },
    // The token-scope caller: a scoped token arrives over the mesh through `entry`'s self-device
    // door (the console channel that also carried it retired with S5 P4).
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
    /// A hostless direct group call: the holder is derived only from verified material (the signed
    /// page grant's stable `page_holder`, or the matched fleet-token record id + authenticated
    /// caller). Nothing here comes from an unsigned frame field, and page-grant renewal reissues a
    /// fresh `jti`/`exp` for the **same** holder id, so open sessions and transactions survive.
    ///
    /// Slice 3 may build this directly; `Caller::Console { token_id: "page:..." | "token:...:..." }`
    /// maps to the same holder, so either spelling is one behavior.
    #[allow(dead_code)]
    // slice 3 currently spells this holder through Caller::Console; door tests cover Direct
    Direct {
        /// The verified holder (`Holder::page(caller, page_holder)` or
        /// `Holder::direct_token(token_id, caller)`).
        holder: &'a Holder,
        /// The exact tool scope / token tools the verified credential permits.
        scopes: &'a [String],
        allow_destructive: bool,
        /// `"page_grant"` or `"fleet_token"` (never a secret).
        credential_kind: &'a str,
        /// The page holder id for a page grant, the token record id for a fleet token.
        credential_id: &'a str,
        /// The authenticated caller device id.
        caller_device_id: &'a str,
        arrival: Arrival,
        trace: Option<&'a str>,
    },
}

impl<'a> Caller<'a> {
    /// The holder this call is bound to (O9): derived once from the authenticated caller.
    ///
    /// For a hostless direct call it is the stable identity (`page:<caller>:<page_holder>` or
    /// `token:<token_id>:<caller>`); for every legacy door it is exactly the holder the device has
    /// always recorded, so existing `terminal.list` rows, goals and receipts keep their shape.
    pub(super) fn holder(self) -> Holder {
        match self {
            Caller::Owner => Holder::install(),
            Caller::Panel => Holder::panel(),
            Caller::Granted { arrival, .. } => Holder {
                kind: match arrival {
                    Arrival::Mesh => HolderKind::Mesh,
                    Arrival::Loopback | Arrival::Panel => HolderKind::Grant,
                },
                token_id: None,
            },
            Caller::Console { token_id, .. } => {
                if let Some(holder) = parse_direct_holder(token_id) {
                    return holder;
                }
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
                    Arrival::Loopback | Arrival::Panel => HolderKind::Grant,
                },
                token_id: None,
            },
            Caller::Direct { holder, .. } => (*holder).clone(),
        }
    }

    /// The audit facts for this caller under `holder` (never a secret).
    ///
    /// Direct page/fleet holders are `scope: "group"` (group MCP served here); every local/legacy
    /// door is `scope: "local"`. A legacy holder keeps the `token_id` field it always had; a page
    /// call has no token id (its credential id is the stable page holder id), and a fleet-token
    /// call prints the record id, with the composite holder id beside it.
    pub(super) fn credential(self, holder: &Holder) -> CredentialFacts {
        let group = holder.kind == HolderKind::Page
            || (holder.kind == HolderKind::Token && holder.caller_device_id().is_some());
        let scope = if group { "group" } else { "local" };
        let caller = holder.caller_device_id().map(str::to_owned);
        match self {
            Caller::Panel => CredentialFacts {
                holder_kind: "panel",
                holder_id: holder.identity(),
                caller_device_id: None,
                credential_kind: "local_page",
                credential_id: "panel".to_owned(),
                token_id: None,
                scope,
            },
            Caller::Owner => CredentialFacts {
                holder_kind: "install",
                holder_id: holder.identity(),
                caller_device_id: None,
                credential_kind: "install_token",
                credential_id: "install".to_owned(),
                token_id: None,
                scope,
            },
            Caller::Granted { arrival, .. } => CredentialFacts {
                holder_kind: holder.kind.as_str(),
                holder_id: holder.identity(),
                caller_device_id: None,
                credential_kind: match arrival {
                    Arrival::Mesh => "mesh_grant",
                    Arrival::Loopback | Arrival::Panel => "console_grant",
                },
                credential_id: holder.kind.as_str().to_owned(),
                token_id: None,
                scope,
            },
            Caller::Console { token_id, .. } => {
                if holder.kind == HolderKind::Page {
                    CredentialFacts {
                        holder_kind: "page",
                        holder_id: holder.identity(),
                        caller_device_id: caller,
                        credential_kind: "page_grant",
                        credential_id: holder.identity(),
                        token_id: None,
                        scope,
                    }
                } else if holder.kind == HolderKind::Token && caller.is_some() {
                    let record_id = holder.token_record_id().unwrap_or(token_id).to_owned();
                    CredentialFacts {
                        holder_kind: "token",
                        holder_id: holder.identity(),
                        caller_device_id: caller,
                        credential_kind: "fleet_token",
                        credential_id: record_id.clone(),
                        token_id: Some(record_id),
                        scope,
                    }
                } else if token_id == "operator" {
                    CredentialFacts {
                        holder_kind: "console",
                        holder_id: holder.identity(),
                        caller_device_id: None,
                        credential_kind: "console_operator",
                        credential_id: "operator".to_owned(),
                        token_id: Some("operator".to_owned()),
                        scope,
                    }
                } else {
                    CredentialFacts {
                        holder_kind: "token",
                        holder_id: holder.identity(),
                        caller_device_id: None,
                        credential_kind: "token",
                        credential_id: token_id.to_owned(),
                        token_id: Some(token_id.to_owned()),
                        scope,
                    }
                }
            }
            Caller::Principal { arrival, .. } => CredentialFacts {
                holder_kind: holder.kind.as_str(),
                holder_id: holder.identity(),
                caller_device_id: None,
                credential_kind: "principal",
                credential_id: match arrival {
                    Arrival::Mesh => "mesh_principal",
                    Arrival::Loopback | Arrival::Panel => "console_principal",
                }
                .to_owned(),
                token_id: None,
                scope,
            },
            Caller::Direct {
                credential_kind,
                credential_id,
                caller_device_id,
                ..
            } => CredentialFacts {
                holder_kind: holder.kind.as_str(),
                holder_id: holder.identity(),
                caller_device_id: Some((*caller_device_id).to_owned()),
                credential_kind: if credential_kind == "page_grant" {
                    "page_grant"
                } else {
                    "fleet_token"
                },
                credential_id: (*credential_id).to_owned(),
                token_id: holder.token_record_id().map(str::to_owned),
                scope: "group",
            },
        }
    }

    /// How this caller's call arrived.
    pub(super) fn arrival(self) -> Arrival {
        match self {
            Caller::Owner | Caller::Panel => Arrival::Loopback,
            Caller::Granted { arrival, .. } => arrival,
            Caller::Console { arrival, .. } => arrival,
            Caller::Principal { arrival, .. } => arrival,
            Caller::Direct { arrival, .. } => arrival,
        }
    }

    /// The calling channel's pinned public key in hex, when the wire authenticates one.
    pub(super) fn peer(self) -> Option<&'a str> {
        match self {
            Caller::Owner | Caller::Panel => None,
            Caller::Granted { peer, .. } => peer,
            Caller::Console { .. } => None,
            Caller::Principal { .. } => None,
            Caller::Direct { .. } => None,
        }
    }

    /// The `trace.call` the sending console minted for this exchange, when it sent one.
    pub(super) fn trace(self) -> Option<&'a str> {
        match self {
            Caller::Owner | Caller::Panel => None,
            Caller::Granted { trace, .. } => trace,
            Caller::Console { trace, .. } => trace,
            Caller::Principal { trace, .. } => trace,
            Caller::Direct { trace, .. } => trace,
        }
    }

    /// What the journal's `subject` says the call came from: the token record when a token proved
    /// it, the wire otherwise. The id is the audit line's `token_id`, never the `srm_` secret.
    /// A hostless page/fleet holder is named by its stable holder id and caller device id so a
    /// journal reader can join it to the group-scope audit row without guessing.
    pub(super) fn subject(self) -> Option<Value> {
        match self {
            Caller::Owner => Some(serde_json::json!({ "door": "loopback" })),
            Caller::Panel => Some(serde_json::json!({ "door": "panel" })),
            Caller::Granted { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
            Caller::Console { token_id, .. } => match parse_direct_holder(token_id) {
                Some(holder) if holder.kind == HolderKind::Page => Some(serde_json::json!({
                    "door": "page",
                    "holder": holder.identity(),
                    "caller": holder.caller_device_id(),
                })),
                Some(holder) => Some(serde_json::json!({
                    "door": "fleet",
                    "holder": holder.identity(),
                    "caller": holder.caller_device_id(),
                    "token": holder.token_record_id(),
                })),
                None => Some(serde_json::json!({ "token": token_id })),
            },
            Caller::Principal { arrival, .. } => {
                Some(serde_json::json!({ "door": arrival.as_str() }))
            }
            Caller::Direct {
                holder,
                credential_kind,
                caller_device_id,
                ..
            } => Some(serde_json::json!({
                "door": if credential_kind == "page_grant" { "page" } else { "fleet" },
                "holder": holder.identity(),
                "caller": caller_device_id,
                "token": holder.token_record_id(),
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_composite_console_token_maps_to_the_hostless_holder() {
        let caller = "a".repeat(64);
        let page_holder = "b".repeat(32);
        let page = format!("page:{caller}:{page_holder}");
        let token = format!("token:tok-1:{caller}");
        for (composite, expected) in [
            (page.as_str(), Holder::page(&caller, &page_holder)),
            (token.as_str(), Holder::direct_token("tok-1", &caller)),
        ] {
            let arrival = Arrival::Mesh;
            let scopes: Vec<String> = Vec::new();
            let caller_door = Caller::Console {
                token_id: composite,
                scopes: &scopes,
                allow_destructive: false,
                arrival,
                trace: Some("trace-1"),
            };
            assert_eq!(caller_door.holder(), expected, "{composite}");
            let facts = caller_door.credential(&expected);
            assert_eq!(facts.holder_id, composite);
            assert_eq!(facts.caller_device_id.as_deref(), Some(caller.as_str()));
            assert_eq!(facts.scope, "group");
        }
    }

    #[test]
    fn a_legacy_token_id_is_never_mistaken_for_a_hostless_holder() {
        let scopes: Vec<String> = Vec::new();
        for token_id in [
            "tok-9",
            "srm_abc",
            "operator",
            "page",
            "page:",
            "token:",
            "token:x:",
            "token::caller",
            "token::",
        ] {
            let holder = Caller::Console {
                token_id,
                scopes: &scopes,
                allow_destructive: false,
                arrival: Arrival::Mesh,
                trace: None,
            }
            .holder();
            assert!(
                holder.kind != HolderKind::Page,
                "{token_id} is not a page holder"
            );
            if token_id == "operator" {
                assert_eq!(holder.kind, HolderKind::Console);
            } else {
                assert_eq!(holder.kind, HolderKind::Token, "{token_id}");
                assert_eq!(holder.caller_device_id(), None, "{token_id}");
                assert_eq!(holder.identity(), format!("token:{token_id}"));
            }
        }
    }

    #[test]
    fn credential_facts_never_carry_a_secret_and_name_the_group_scope() {
        let caller = "c".repeat(64);
        let page_holder = "d".repeat(32);
        let holder = Holder::page(&caller, &page_holder);
        let credential_id = format!("page:{caller}:{page_holder}");
        let scopes = vec!["terminal.read".to_owned()];
        let direct = Caller::Direct {
            holder: &holder,
            scopes: &scopes,
            allow_destructive: false,
            credential_kind: "page_grant",
            credential_id: &credential_id,
            caller_device_id: &caller,
            arrival: Arrival::Mesh,
            trace: Some("trace-9"),
        };
        let facts = direct.credential(&holder);
        assert_eq!(facts.holder_kind, "page");
        assert_eq!(facts.holder_id, format!("page:{caller}:{page_holder}"));
        assert_eq!(facts.caller_device_id.as_deref(), Some(caller.as_str()));
        assert_eq!(facts.credential_kind, "page_grant");
        assert_eq!(facts.credential_id, facts.holder_id);
        assert_eq!(facts.token_id, None, "a page call has no token record");
        assert_eq!(facts.scope, "group");

        let token_holder = Holder::direct_token("tok-7", &caller);
        let direct = Caller::Direct {
            holder: &token_holder,
            scopes: &scopes,
            allow_destructive: true,
            credential_kind: "fleet_token",
            credential_id: "tok-7",
            caller_device_id: &caller,
            arrival: Arrival::Mesh,
            trace: None,
        };
        let facts = direct.credential(&token_holder);
        assert_eq!(facts.holder_kind, "token");
        assert_eq!(facts.holder_id, format!("token:tok-7:{caller}"));
        assert_eq!(facts.caller_device_id.as_deref(), Some(caller.as_str()));
        assert_eq!(facts.credential_kind, "fleet_token");
        assert_eq!(facts.credential_id, "tok-7");
        assert_eq!(facts.token_id.as_deref(), Some("tok-7"));
        assert_eq!(facts.scope, "group");

        let install = Caller::Owner.credential(&Holder::install());
        assert_eq!(install.scope, "local");
        assert_eq!(install.holder_kind, "install");
        assert_eq!(install.token_id, None);
    }
}
