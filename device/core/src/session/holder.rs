//! The door a call arrived through, and who holds a session.

/// The door a call arrived through: the only thing a holder says about who did it.
///
/// There is no person here and no rank. `Install` is the device's own door (the direct `/mcp` door
/// arrives as its owner), `Panel` is the device page, `Console` is the console's operator, `Token`
/// is a client token, `Grant` is a grant's console arrival and `Mesh` a peer device.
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
}

impl HolderKind {
    /// Whether this door is a client credential: a token, a grant or a mesh peer.
    ///
    /// A client's work is **session-bound** (decision §3.1): a client may not open a device-scope
    /// transaction, because the machine's own surfaces are the ones that act on the machine without
    /// a session. `Console` is the human operator at the console, `Install` is the device's own door
    /// (the direct `/mcp` client and the operator's install token) and `Panel` is the device's page:
    /// those three are the Owner-side doors, and they keep device-scope transactions.
    pub fn is_client_credential(self) -> bool {
        matches!(
            self,
            HolderKind::Token | HolderKind::Grant | HolderKind::Mesh
        )
    }
}

/// Who holds a session or wrote a claim: a door and, for a token, which token.
///
/// Equality covers `token_id`, because "which credential" is the question the record answers; two
/// tokens at the same door are two holders. The holder is attribution only (decision §3.1): it
/// gates nothing, and no rule here asks it for permission. It is a hash key because the device's
/// device-scope transaction slot is keyed by it — two tokens are two slots, while every direct
/// client shares `install` (and therefore always names its transaction explicitly).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Holder {
    /// The door the call arrived through.
    pub kind: HolderKind,
    /// The credential's id, when the door has one: a client token's record id, or the console's own
    /// name for the operator. Never a person's name.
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
    fn only_the_three_client_doors_are_client_credentials() {
        // A client's work is session-bound (decision §3.1). The console's operator, the panel and
        // the install door are the machine's own surfaces: they keep device-scope transactions.
        for kind in [HolderKind::Token, HolderKind::Grant, HolderKind::Mesh] {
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
}
