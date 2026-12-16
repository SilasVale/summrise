//! The doors one frame is admitted through, and the admission each returns.
//!
//! A door is the caller-injected facts of one check: the mesh peer and its revocation snapshot,
//! the principal credential and the pin it is verified against. [`admit_principal`] is the one
//! verifier; [`Admitted`] is what the pass hands back to the caller.

use ed25519_dalek::VerifyingKey;

use super::{
    c4_epoch_confirm_enabled, c4_max_age_enabled, GrantEnvelope, GrantRefusal, PrincipalCredential,
    TokenScope, MAX_CREDENTIAL_BYTES,
};

/// The authenticated mesh peer, and the snapshot that may refuse it.
///
/// The session already proved the peer's key; this is the console's signed statement that the
/// identity is revoked. It is a transport refusal inside the one admission pass, never a second
/// authorization function.
pub(crate) struct PeerDoor<'a> {
    /// The peer id the channel authenticated.
    pub(crate) peer: &'a str,
    /// The device's pinned revocation snapshot.
    pub(crate) revocations: &'a crate::revocations::RevocationPin,
}

/// Admit one remote frame, or say why not.
///
/// The order is the console's, unchanged: the signature first, because nothing in the grant is
/// believed before the bytes are the console's; then the device it names; then its expiry; and last
/// the tool, which is only meaningful once the grant is authentic and live.
#[derive(Clone, Debug)]
pub(crate) enum Admitted<'a> {
    Grant(&'a GrantEnvelope),
    Token(&'a TokenScope),
    /// A verified portable principal, owned because the verifier builds a fresh admission.
    Principal(crate::principal::AdmittedPrincipal),
    /// A verified control-only fact (M5 P7): it confirmed the workspace pin and carries no
    /// call, so it is admitted without an answer, a refusal audit row or a journal row.
    Control,
}

impl PartialEq for Admitted<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Admitted::Grant(a), Admitted::Grant(b)) => a == b,
            (Admitted::Token(a), Admitted::Token(b)) => {
                a.token_id == b.token_id && a.scopes == b.scopes
            }
            (Admitted::Principal(a), Admitted::Principal(b)) => a == b,
            (Admitted::Control, Admitted::Control) => true,
            _ => false,
        }
    }
}

/// The caller-injected facts the C1 verifier needs at a frame door.
///
/// The flag is the caller's `Option`: `None` means this build ignores the additive member, exactly
/// as a device that predates it would. Nothing here reads a clock or a global pin: a copy of P3-4's
/// pin is passed in, and only the caller may raise it with the signed epoch outcome.
#[derive(Clone)]
pub(crate) struct PrincipalDoor<'a> {
    /// The proof's target: `mcp:<64 hex>` for every MCP frame.
    pub(crate) target: &'a str,
    /// A copy of the device's pinned workspace and epoch floor.
    pub(crate) pin: Option<crate::node::WorkspacePin>,
    /// The single-use holder-proof log, shared across transports.
    pub(crate) replay: &'a crate::principal::ReplayLog,
    /// The workspace root key; without it no assertion can be believed.
    pub(crate) root_key: Option<VerifyingKey>,
    /// The lowest epoch subkey this door still believes: the process floor (the deployment flag
    /// and the persisted learned floor, whichever is higher; a malformed flag revokes nothing,
    /// exactly as it does at the entry). Injected as a field (not read at the door) so a test
    /// can name its own floor; `new()` fills it from [`crate::node::process_min_epoch`], the same
    /// seam the entry trust and admission paths read.
    pub(crate) subkey_min_epoch: u64,
}

impl<'a> PrincipalDoor<'a> {
    /// The door one request target is served by: the caller supplies the target, the shared
    /// replay log and the root key; the pin is always this boot's, so a door cannot be built
    /// around a stale workspace pin.
    pub(crate) fn new(
        target: &'a str,
        replay: &'a crate::principal::ReplayLog,
        root_key: Option<VerifyingKey>,
    ) -> Self {
        PrincipalDoor {
            target,
            pin: crate::node::current_pin(),
            replay,
            root_key,
            subkey_min_epoch: crate::node::process_min_epoch(),
        }
    }
}

/// Whether the signed role may use this door. Services are for operators and admins; the two
/// administrative doors need an admin, and a page door is the read surface every signed role may
/// reach, a member included.
pub(crate) fn role_permitted(role: &summrise_protocol::Role, target: &str) -> bool {
    use summrise_protocol::Role;
    match target.split_once(':').map(|(door, _)| door) {
        Some("ops") | Some("panel") => matches!(role, Role::Admin),
        Some("mcp") | Some("service") => matches!(role, Role::Operator | Role::Admin),
        Some("page") => matches!(role, Role::Member | Role::Operator | Role::Admin),
        _ => false,
    }
}

/// Verify one principal credential and hand its admission back to the one authorization pass.
///
/// `request` is the call this door is serving, as the door knows it: the verifier hashes it and
/// compares the holder's signed `request_hash` inside the same pass, so a captured proof cannot be
/// forwarded with a different call. A door never passes a hash it computed itself.
pub(crate) fn admit_principal(
    credential: &PrincipalCredential,
    certificate: Option<&summrise_protocol::SubkeyCertificate>,
    door: &PrincipalDoor<'_>,
    request: &crate::principal::RequestBinding<'_>,
    now_ms: i64,
) -> Result<crate::principal::AdmittedPrincipal, GrantRefusal> {
    let bytes = serde_json::to_string(credential)
        .map_err(|_| GrantRefusal::PrincipalDenied("malformed"))?
        .len();
    if bytes > MAX_CREDENTIAL_BYTES {
        return Err(GrantRefusal::PrincipalDenied("malformed"));
    }
    let now = now_ms.max(0) as u64;
    let pin = door
        .pin
        .as_ref()
        .ok_or(GrantRefusal::PrincipalDenied("unpinned"))?;
    // The key this assertion's signature is checked with, chosen exclusively: no certificate
    // is the pinned root exactly as before; a certificate is believed only after its chain
    // verifies against that root at the assertion's own grant epoch under this door's floor,
    // and then it is its subkey - never both. A frame that claims a chain is bound by it, so
    // a present-but-broken certificate (bad root signature, revoked or mismatched epoch,
    // expired) is the one closed signature refusal, never a silent fallback to the root.
    // The derivation runs before the verifier, so a chain refusal consumes no replay nonce:
    // the same proof presented again with a good certificate can still be admitted. With no
    // pinned root there is no anchor to chain to, so a certificate is refused the same way;
    // without one the `None` reaches the verifier and refuses as it always did. The epoch
    // read here is untrusted until the signature verifies under the derived key - the same
    // reason the route door reads its grant's epoch before believing it.
    let derived_key = match door.root_key {
        Some(root) => {
            let trust = crate::entry::subkey::SubkeyTrust {
                root_key: root,
                min_epoch: door.subkey_min_epoch,
            };
            Some(
                trust
                    .document_key(certificate, credential.assertion.assertion.grant_epoch, now)
                    .map_err(|_| GrantRefusal::PrincipalDenied("bad_signature"))?,
            )
        }
        None if certificate.is_some() => {
            return Err(GrantRefusal::PrincipalDenied("bad_signature"));
        }
        None => None,
    };
    let admitted = crate::principal::verify_with_key_for_request(
        credential,
        crate::principal::AssertionContext {
            workspace_pin: Some((pin.workspace(), pin.grant_epoch())),
            target: door.target,
            now_ms: now,
            enforce_max_age: c4_max_age_enabled(),
            enforce_confirm: c4_epoch_confirm_enabled(),
            pin_confirmed: pin.is_confirmed(),
        },
        request,
        door.replay,
        derived_key.as_ref(),
    )
    .map_err(|refusal| GrantRefusal::PrincipalDenied(refusal.code()))?;
    if !role_permitted(&admitted.role, door.target) {
        return Err(GrantRefusal::PrincipalDenied("role_denied"));
    }
    // A higher signed epoch is a fact the root signed, so the caller may raise its own floor. The
    // verifier only reports the outcome; P3-4's pin API remains the only writer.
    if let crate::principal::EpochOutcome::Raised(epoch) = admitted.epoch_outcome {
        crate::node::raise_pin(pin.workspace(), epoch, now);
    }
    Ok(admitted)
}

#[cfg(test)]
mod tests {
    use super::super::tests::device_id;
    use super::*;
    use summrise_protocol::Role;

    #[test]
    fn only_the_page_door_admits_a_member() {
        let id = device_id();
        // (door, member, operator, admin): the page door is the member's one read surface, the
        // two administrative doors stay admin-only, and services stay operator-and-up.
        let expected = [
            ("ops", false, false, true),
            ("panel", false, false, true),
            ("mcp", false, true, true),
            ("service", false, true, true),
            ("page", true, true, true),
            ("unknown", false, false, false),
        ];
        for (door, member, operator, admin) in expected {
            let target = format!("{door}:{id}");
            for (role, permitted) in [
                (Role::Member, member),
                (Role::Operator, operator),
                (Role::Admin, admin),
            ] {
                assert_eq!(
                    role_permitted(&role, &target),
                    permitted,
                    "{} at the {door} door",
                    role.as_str()
                );
            }
        }
    }
}
