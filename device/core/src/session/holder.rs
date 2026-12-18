//! The door a call arrived through, and who holds a session.
//!
//! O9 (hostless group architecture §6.5) makes the holder the **ownership boundary** for a
//! session and its transaction, not only an attribution: a hostless page call is held by
//! `page:<caller_device_id>:<page_holder>` (stable across page-grant renewal) and a hostless
//! fleet-token call by `token:<token_id>:<caller_device_id>` (moving the bearer to another
//! caller changes the holder). Legacy doors keep the identities they always had
//! (`install`, `panel`, `console:operator`, `token:<id>`, `grant`, `mesh`), so existing
//! local/console/grant tests and wire shapes stay exactly as they were.

/// The door a call arrived through: the kind of credential that made it.
///
/// There is no person here and no rank. `Install` is the device's own door (the direct `/mcp` door
/// arrives as its owner), `Panel` is the device page, `Console` is the console's operator, `Token`
/// is a client token, `Grant` is a grant's console arrival, `Mesh` a peer device and `Page` a
/// hostless group page's caller grant (O9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HolderKind {
    /// The device's own door: the direct `/mcp` client and the operator's install token.
    Install,
    /// The device's local panel.
    Panel,
    /// The console's operator.
    Console,
    /// A client token.
    Token,
    /// A grant that arrived through the console.
    Grant,
    /// A peer device.
    Mesh,
    /// A hostless group page's caller grant: `page:<caller_device_id>:<page_holder>`.
    ///
    /// The page-holder id is stable across page-grant renewal, so an open remote session and
    /// transaction survive the five-minute grant boundary. The caller device id is part of the
    /// holder, so another member's page cannot reach this page's session.
    Page,
}

impl HolderKind {
    /// The wire spelling of the door, shared by `terminal.list`, receipts and the audit rows.
    pub fn as_str(self) -> &'static str {
        match self {
            HolderKind::Install => "install",
            HolderKind::Panel => "panel",
            HolderKind::Console => "console",
            HolderKind::Token => "token",
            HolderKind::Grant => "grant",
            HolderKind::Mesh => "mesh",
            HolderKind::Page => "page",
        }
    }

    /// Whether this door is a client credential: a token, a grant, a mesh peer or a hostless page.
    ///
    /// A client's work is **session-bound** (decision §3.1): a client may not open a device-scope
    /// transaction, because the machine's own surfaces are the ones that act on the machine without
    /// a session. `Console` is the human operator at the console, `Install` is the device's own door
    /// (the direct `/mcp` client and the operator's install token) and `Panel` is the device's page:
    /// those three are the Owner-side doors, and they keep device-scope transactions.
    pub fn is_client_credential(self) -> bool {
        matches!(
            self,
            HolderKind::Token | HolderKind::Grant | HolderKind::Mesh | HolderKind::Page
        )
    }

    /// Whether this door is one of the machine's own Owner-side doors.
    ///
    /// They keep the local operator semantics: device-scope transactions, the panel's cleanup, and
    /// `may_write_goal`. They are **not** a bypass around a remote holder's session (O9): an Owner
    /// door may operate on a local (non-client) session, while a `page`, `token`, `grant` or `mesh`
    /// session belongs to its holder alone.
    pub fn is_owner_door(self) -> bool {
        matches!(
            self,
            HolderKind::Install | HolderKind::Panel | HolderKind::Console
        )
    }
}

/// Who holds a session or wrote a claim: a door and the stable identity of the credential.
///
/// Equality covers `token_id`, because "which credential" is the question the record answers; two
/// tokens at the same door are two holders. O9 binds sessions and transactions to the holder: the
/// stable identity is [`Holder::identity`] — `page:<caller>:<page_holder>` or
/// `token:<token_id>:<caller>` for hostless calls, and the legacy `(kind, token_id)` pair for
/// every existing door. It is a hash key because the device-scope transaction slot is keyed by
/// it — two tokens are two slots, while every direct client shares `install` (and therefore always
/// names its transaction explicitly).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Holder {
    /// The door the call arrived through.
    pub kind: HolderKind,
    /// The credential's identity, when the door has one.
    ///
    /// Legacy doors: a client token's record id, or the console's own name for the operator.
    /// Hostless page calls: `page:<caller_device_id>:<page_holder>` (the whole stable holder id).
    /// Hostless fleet-token calls: `token:<token_id>:<caller_device_id>` (the composite identity;
    /// [`Holder::token_record_id`] answers the bare record id for labels and the audit).
    /// Never a secret and never a person's name.
    pub token_id: Option<String>,
}

impl Holder {
    /// The device's own door: the direct `/mcp` client and the operator's install token.
    pub fn install() -> Holder {
        Holder {
            kind: HolderKind::Install,
            token_id: None,
        }
    }

    /// The device's local panel: the person standing at this machine, with no credential record
    /// beside the door.
    pub fn panel() -> Holder {
        Holder {
            kind: HolderKind::Panel,
            token_id: None,
        }
    }

    /// A hostless page caller's holder: `page:<caller_device_id>:<page_holder>`.
    ///
    /// The page-holder id is the stable identity that survives page-grant renewal; it is validated
    /// by the direct path (32 lowercase hex) and never comes from an unsigned frame field.
    pub fn page(caller_device_id: &str, page_holder_id: &str) -> Holder {
        Holder {
            kind: HolderKind::Page,
            token_id: Some(format!("page:{caller_device_id}:{page_holder_id}")),
        }
    }

    /// A hostless fleet-token caller's holder: `token:<token_id>:<caller_device_id>`.
    ///
    /// Moving the bearer to another caller changes the caller device id and therefore the holder,
    /// so its sessions and transactions are not reachable from the new caller.
    pub fn direct_token(token_id: &str, caller_device_id: &str) -> Holder {
        Holder {
            kind: HolderKind::Token,
            token_id: Some(format!("token:{token_id}:{caller_device_id}")),
        }
    }

    /// The stable holder identity used for bindings, refusal keys and audit rows.
    ///
    /// Hostless page and fleet-token holders already carry their caller in `token_id`; every other
    /// door keeps its legacy identity (`install`, `panel`, `console:operator`, `token:<id>`,
    /// `grant`, `mesh`).
    ///
    /// Only a **full** fleet-token composite (`token:<nonempty record_id>:<nonempty caller>`) keeps
    /// the raw composite identity. A legacy console token id that merely starts with `token:`
    /// (`token:`, `token:x:`) is not a hostless holder and keeps the legacy `token:<id>` identity
    /// (`token:token:`, `token:token:x:`), so it can never be mistaken for a composite caller.
    pub fn identity(&self) -> String {
        match self.token_id.as_deref() {
            Some(id) if matches!(self.kind, HolderKind::Page) => id.to_owned(),
            Some(id) if matches!(self.kind, HolderKind::Token) && Self::is_token_composite(id) => {
                id.to_owned()
            }
            Some(id) => format!("{}:{id}", self.kind.as_str()),
            None => self.kind.as_str().to_owned(),
        }
    }

    /// Whether a token id has the full hostless composite shape
    /// `token:<nonempty record_id>:<nonempty caller_device_id>`.
    ///
    /// The direct path's parser validates the same shape before minting a composite holder; a
    /// legacy console token id that merely starts with `token:` is not one.
    fn is_token_composite(id: &str) -> bool {
        id.strip_prefix("token:")
            .and_then(|rest| rest.rsplit_once(':'))
            .is_some_and(|(record_id, caller)| !record_id.is_empty() && !caller.is_empty())
    }

    /// The caller device id a hostless holder is bound to, when it is one.
    pub fn caller_device_id(&self) -> Option<&str> {
        match self.kind {
            HolderKind::Page => self
                .token_id
                .as_deref()
                .and_then(|id| id.strip_prefix("page:"))
                .and_then(|rest| rest.split_once(':'))
                .map(|(caller, _)| caller)
                .filter(|caller| !caller.is_empty()),
            HolderKind::Token => self
                .token_id
                .as_deref()
                .filter(|id| Self::is_token_composite(id))
                .and_then(|id| id.rsplit_once(':'))
                .map(|(_, caller)| caller),
            _ => None,
        }
    }

    /// The stable page-holder id of a hostless page holder.
    pub fn page_holder_id(&self) -> Option<&str> {
        if self.kind != HolderKind::Page {
            return None;
        }
        self.token_id
            .as_deref()
            .and_then(|id| id.strip_prefix("page:"))
            .and_then(|rest| rest.split_once(':'))
            .map(|(_, page_holder)| page_holder)
            .filter(|page_holder| !page_holder.is_empty())
    }

    /// The fleet-token record id, for a token holder (legacy record id or hostless composite).
    ///
    /// This is the id labels and audit rows print: never the bearer and never the composite
    /// `token:<id>:<caller>` identity key (which [`Holder::identity`] answers).
    pub fn token_record_id(&self) -> Option<&str> {
        if self.kind != HolderKind::Token {
            return None;
        }
        let id = self.token_id.as_deref()?;
        if Self::is_token_composite(id) {
            id.strip_prefix("token:")
                .and_then(|rest| rest.rsplit_once(':'))
                .map(|(token_id, _)| token_id)
        } else {
            Some(id)
        }
    }

    /// Whether the holder is one of the machine's own Owner-side doors.
    pub fn is_owner_door(&self) -> bool {
        self.kind.is_owner_door()
    }
}

/// Whether `by` may operate on a session or transaction owned by `owner` (O9).
///
/// A holder owns its sessions and transactions: only the same holder may read, write, resize,
/// close, screen or attach it (`terminal.*`), begin its transaction, or ride its transaction.
/// The machine's own Owner-side doors keep their legacy authority over **local** (non-client)
/// sessions: `install`, `panel` and `console` may operate on an install/panel/console session, so
/// the operator's local surfaces do not break. They may not reach a `page`, `token`, `grant` or
/// `mesh` session: that session belongs to its holder alone (a foreign read is `session_not_owned`,
/// not `txn_required`).
pub fn may_operate_session(owner: &Holder, by: &Holder) -> bool {
    owner == by || (by.is_owner_door() && !owner.kind.is_client_credential())
}

#[cfg(test)]
pub(crate) fn holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
    Holder {
        kind,
        token_id: token_id.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_holder_names_a_door_and_never_a_person() {
        // The kind names the door a call arrived through; `token_id` names the credential. A person
        // is never a holder, and two tokens at the same door are two different holders.
        assert_ne!(
            holder(HolderKind::Token, Some("srm_a")),
            holder(HolderKind::Token, Some("srm_b")),
            "equality includes token_id: two tokens are two holders"
        );
        assert_eq!(
            holder(HolderKind::Token, Some("srm_a")),
            holder(HolderKind::Token, Some("srm_a")),
            "the same door and the same credential is the same holder"
        );
        assert_eq!(
            holder(HolderKind::Install, None).token_id,
            None,
            "a door without a credential carries no id"
        );
        assert_eq!(
            Holder::install(),
            holder(HolderKind::Install, None),
            "the install door is the direct /mcp client's holder"
        );
        assert_eq!(
            Holder::panel(),
            holder(HolderKind::Panel, None),
            "the panel is a door with no credential record"
        );
        assert_ne!(
            holder(HolderKind::Console, Some("operator")),
            holder(HolderKind::Token, Some("operator")),
            "the door is part of the value, not decoration"
        );
        for kind in [
            HolderKind::Install,
            HolderKind::Panel,
            HolderKind::Console,
            HolderKind::Token,
            HolderKind::Grant,
            HolderKind::Mesh,
            HolderKind::Page,
        ] {
            assert_eq!(
                holder(kind, None),
                Holder {
                    kind,
                    token_id: None
                },
                "{kind:?} is a door with no credential"
            );
        }
    }

    #[test]
    fn only_the_client_doors_are_client_credentials() {
        // A client's work is session-bound (decision §3.1). The console's operator, the panel and
        // the install door are the machine's own surfaces: they keep device-scope transactions.
        for kind in [
            HolderKind::Token,
            HolderKind::Grant,
            HolderKind::Mesh,
            HolderKind::Page,
        ] {
            assert!(
                kind.is_client_credential(),
                "{kind:?} is a client credential"
            );
        }
        for kind in [HolderKind::Install, HolderKind::Panel, HolderKind::Console] {
            assert!(
                !kind.is_client_credential(),
                "{kind:?} is one of the machine's own surfaces"
            );
        }
    }

    #[test]
    fn a_page_holder_carries_the_caller_and_the_stable_page_holder() {
        let caller = "a".repeat(64);
        let page_holder = "b".repeat(32);
        let holder = Holder::page(&caller, &page_holder);
        assert_eq!(holder.kind, HolderKind::Page);
        assert_eq!(
            holder.identity(),
            format!("page:{caller}:{page_holder}"),
            "the stable identity is the wire holder id"
        );
        assert_eq!(holder.caller_device_id(), Some(caller.as_str()));
        assert_eq!(holder.page_holder_id(), Some(page_holder.as_str()));
        assert_eq!(holder.token_record_id(), None);
        assert!(holder.kind.is_client_credential());
        assert!(!holder.is_owner_door());
        // Two page tabs on the same caller are two holders; the same tab renewed is the same holder.
        assert_ne!(holder, Holder::page(&caller, &"c".repeat(32)));
        assert_eq!(holder, Holder::page(&caller, &page_holder));
        // Another caller's page with the same tab id is a different holder.
        assert_ne!(holder, Holder::page(&"d".repeat(64), &page_holder));
    }

    #[test]
    fn a_direct_token_holder_is_the_token_and_the_caller() {
        let caller = "e".repeat(64);
        let legacy = Holder {
            kind: HolderKind::Token,
            token_id: Some("tok-9".to_owned()),
        };
        let direct = Holder::direct_token("tok-9", &caller);
        assert_eq!(direct.kind, HolderKind::Token);
        assert_eq!(direct.identity(), format!("token:tok-9:{caller}"));
        assert_eq!(direct.caller_device_id(), Some(caller.as_str()));
        assert_eq!(direct.page_holder_id(), None);
        assert_eq!(direct.token_record_id(), Some("tok-9"));
        assert_eq!(
            legacy.token_record_id(),
            Some("tok-9"),
            "the legacy record id is its own token id"
        );
        assert_eq!(
            legacy.identity(),
            "token:tok-9",
            "a legacy token keeps its identity"
        );
        assert_eq!(legacy.caller_device_id(), None);
        // Moving the bearer to another caller is a different holder.
        assert_ne!(direct, Holder::direct_token("tok-9", &"f".repeat(64)));
        // A direct token never collides with a legacy token of the same record id or a page.
        assert_ne!(direct, legacy);
        assert_ne!(
            Holder::direct_token("page", &caller),
            Holder::page(&caller, &"b".repeat(32))
        );
    }

    #[test]
    fn a_malformed_token_composite_keeps_the_legacy_identity() {
        // A legacy console token id that merely starts with `token:` is not a hostless composite:
        // only `token:<nonempty record>:<nonempty caller>` is one. Malformed ids fall back to the
        // legacy `token:<id>` identity and bind to no caller.
        let real_caller = "c".repeat(64);
        for malformed in ["token:", "token:x:", "token::caller", "token::"] {
            let legacy = Holder {
                kind: HolderKind::Token,
                token_id: Some(malformed.to_owned()),
            };
            assert_eq!(
                legacy.identity(),
                format!("token:{malformed}"),
                "a malformed composite keeps the legacy identity"
            );
            assert_eq!(
                legacy.caller_device_id(),
                None,
                "{malformed} binds to no caller"
            );
            assert_eq!(
                legacy.token_record_id(),
                Some(malformed),
                "{malformed} is its own record id"
            );
            assert_ne!(
                legacy.identity(),
                Holder::direct_token("token", &real_caller).identity(),
                "a legacy token id never collides with a full composite"
            );
        }
        // The full composite shape keeps its raw identity and its caller.
        let caller = "a".repeat(64);
        let direct = Holder::direct_token("tok-9", &caller);
        assert_eq!(direct.identity(), format!("token:tok-9:{caller}"));
        assert_eq!(direct.caller_device_id(), Some(caller.as_str()));
        assert_eq!(direct.token_record_id(), Some("tok-9"));
        // A composite with a record id that itself contains a colon still keeps the caller last.
        let second_caller = "b".repeat(64);
        let colon_record = Holder::direct_token("tok:9", &second_caller);
        assert_eq!(
            colon_record.identity(),
            format!("token:tok:9:{second_caller}")
        );
        assert_eq!(
            colon_record.token_record_id(),
            Some("tok:9"),
            "the caller is the rightmost field"
        );
        assert_eq!(
            colon_record.caller_device_id(),
            Some(second_caller.as_str())
        );
    }

    #[test]
    fn only_the_holder_or_a_local_owner_door_operates_a_session() {
        let caller = "a".repeat(64);
        let page = Holder::page(&caller, &"b".repeat(32));
        let other_page = Holder::page(&caller, &"c".repeat(32));
        let install = Holder::install();
        let panel = Holder::panel();
        let console = Holder {
            kind: HolderKind::Console,
            token_id: Some("operator".to_owned()),
        };
        let token = Holder::direct_token("tok-1", &caller);
        let install_session = Holder::install();
        let token_session = Holder {
            kind: HolderKind::Token,
            token_id: Some("tok-legacy".to_owned()),
        };
        // The holder always operates its own session.
        assert!(may_operate_session(&page, &page));
        assert!(may_operate_session(&token, &token));
        assert!(may_operate_session(&install_session, &install));
        // A foreign holder never does.
        assert!(!may_operate_session(&page, &other_page));
        assert!(!may_operate_session(&page, &token));
        assert!(!may_operate_session(&token, &page));
        // Owner doors keep legacy authority over local (non-client) sessions...
        for owner in [&install, &panel, &console] {
            assert!(may_operate_session(&install_session, owner));
        }
        assert!(may_operate_session(&console, &install));
        assert!(may_operate_session(&install, &console));
        // ...but never over a remote/client holder's session (O9).
        for owner in [&install, &panel, &console] {
            for owned in [&page, &token, &token_session] {
                assert!(
                    !may_operate_session(owned, owner),
                    "an Owner door must not reach a client/remote session"
                );
            }
        }
    }
}
