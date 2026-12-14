//! The one admission pass: a frame and its grant, admitted once for every transport.
//!
//! Two transports deliver the same frame and both must reach the same decision about it, so the
//! decision lives here, in one function: the signature against the console key, the device the
//! grant names, its expiry with the clock-skew allowance, and the tool a `tools/call` asks for.

use ed25519_dalek::VerifyingKey;

use summrise_core::grant::{self, CLOCK_SKEW_MS};

use super::{
    admit_max_age, admit_principal, c4_epoch_confirm_enabled, requested_tool, Admitted,
    GrantRefusal, NonceLog, PrincipalDoor, RemoteFrame,
};

/// Where a frame came from, which decides what may authorize it.
///
/// A GRANT is self-authenticating: the console's key signed it, so it is admitted on any transport.
/// A TOKEN SCOPE has no signature at all — the console's authenticated channel is what stands behind
/// it — so it is admitted only when the frame arrived over that channel. A mesh peer is
/// authenticated as a peer, not as the console, and must never be able to name its own scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transport {
    Console,
    Mesh,
}

/// The legacy entry point, kept for the byte-identical tests; production calls the C1 form.
#[cfg(test)]
pub(crate) fn admit<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    transport: Transport,
    nonces: &NonceLog,
) -> Result<Admitted<'a>, GrantRefusal> {
    admit_with_principal(frame, device_id, key, now_ms, transport, nonces, None)
}

/// The same one admission, with the optional C1 door facts.
///
/// With `principal: None` (flag off, or a build that predates C1) the member is ignored and the
/// legacy token/grant path is byte-identical. With facts present, exactly one authority is read:
/// two authorities in one frame are `Malformed`, never first-wins, and a signed assertion is
/// admitted on both transports because it proves possession of a holder key, not channel trust.
pub(crate) fn admit_with_principal<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    transport: Transport,
    nonces: &NonceLog,
    principal: Option<&PrincipalDoor<'_>>,
) -> Result<Admitted<'a>, GrantRefusal> {
    if let (Some(credential), Some(door)) = (frame.principal.as_ref(), principal) {
        if frame.grant.is_some() || frame.token.is_some() {
            return Err(GrantRefusal::PrincipalDenied("malformed"));
        }
        // A holder proof is bound to one request, so a frame carrying one must carry the request
        // the proof was made for: without it there is nothing to compare, and the answer is a
        // refusal, never a fall back to the unbound check.
        let request = frame
            .mcp
            .as_ref()
            .ok_or(GrantRefusal::PrincipalDenied("malformed"))?;
        let admitted = admit_principal(
            credential,
            door,
            &crate::principal::RequestBinding::Mcp(request),
            now_ms,
        )?;
        return Ok(Admitted::Principal(admitted));
    }
    if let Some(scope) = frame.token.as_ref() {
        if transport != Transport::Console {
            return Err(GrantRefusal::NoGrant);
        }
        // The console authenticated the token; the device still checks the facts the console's
        // record promised, exactly as it checks a grant's: the device, the expiry, the tool.
        if scope.device_id != device_id {
            return Err(GrantRefusal::DeviceMismatch);
        }
        if scope.expires_at_ms.is_some_and(|expires_at| {
            now_ms.saturating_sub(CLOCK_SKEW_MS) >= i64::try_from(expires_at).unwrap_or(i64::MAX)
        }) {
            return Err(GrantRefusal::Expired);
        }
        if let Some(tool) = frame.mcp.as_ref().and_then(requested_tool) {
            // The control plane is admitted before the scope's list is asked, so a record that
            // predates `txn.*` can still group its work; `*` is a wildcard for everything else,
            // as it is on the console.
            if !summrise_core::auth::permits(&scope.scopes, tool) {
                return Err(GrantRefusal::ToolNotCovered);
            }
        }
        return Ok(Admitted::Token(scope));
    }
    let envelope = frame.grant.as_ref().ok_or(GrantRefusal::NoGrant)?;
    // The channel itself is authenticated by this device's registration token; the pinned key adds
    // a signature over console frames. A build without a usable key must not lose the channel (that
    // is a permission limit the operator asked not to have), so an unpinned build trusts the
    // transport it already authenticated.
    if let Some(key) = key {
        grant::verify(&envelope.grant, &envelope.signature, key)
    } else {
        Ok(())
    }
    .map_err(|_| GrantRefusal::BadSignature)?;
    crate::node::admit_credential_epoch(
        envelope.grant.grant_epoch,
        c4_epoch_confirm_enabled(),
        now_ms.max(0) as u64,
    )
    .map_err(|refusal| match refusal {
        crate::node::EpochRefusal::Stale => GrantRefusal::StaleEpoch,
        crate::node::EpochRefusal::Unconfirmed => GrantRefusal::EpochUnconfirmed,
    })?;
    admit_max_age(
        envelope.grant.grant_epoch,
        envelope
            .grant
            .expires_at_ms
            .saturating_sub(now_ms.max(0) as u64),
    )?;
    if envelope.grant.device_id != device_id {
        return Err(GrantRefusal::DeviceMismatch);
    }
    // The console signs an expiry from its clock, and the device reads it with a different clock:
    // subtracting `CLOCK_SKEW_MS` from "now" means a grant may run for up to five minutes past its
    // stated expiry. That is the deliberate cost of device clock drift — a device whose clock runs
    // slow must not refuse every frame at the stated instant — and it widens only the time window,
    // never the tools the grant names.
    let expired_at = i64::try_from(envelope.grant.expires_at_ms).unwrap_or(i64::MAX);
    if now_ms.saturating_sub(CLOCK_SKEW_MS) >= expired_at {
        return Err(GrantRefusal::Expired);
    }
    if let Some(tool) = frame.mcp.as_ref().and_then(requested_tool) {
        // The control plane is admitted before the grant's coverage is asked. Every other tool is
        // still compared exactly: a signed grant's names are a permission, never a glob.
        if !summrise_core::registry::control_plane(tool)
            && !envelope.grant.tools.iter().any(|allowed| allowed == tool)
        {
            return Err(GrantRefusal::ToolNotCovered);
        }
    }
    // A grant with an empty nonce came from a console that predates the field; refusing it would
    // break a live console during a rolling update, so it is admitted exactly as before.
    if !envelope.grant.nonce.is_empty()
        && !nonces.first_use(&envelope.grant.nonce, envelope.grant.expires_at_ms, now_ms)
    {
        return Err(GrantRefusal::Replay);
    }
    Ok(Admitted::Grant(envelope))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        call, device_id, door_frame, grant_for, now_ms, pinned_workspace, principal_door,
        remote_frame, signed_by, signed_principal, signed_principal_bound_to,
        signed_principal_with_epoch, signing, workspace, DOOR_NOW,
    };
    use super::*;

    use ed25519_dalek::SigningKey;
    use serde_json::{json, Value};

    use summrise_core::grant::Grant;
    use summrise_protocol::{PrincipalCredential, Role, TokenScope};

    #[test]
    fn a_grant_the_pinned_key_signed_for_this_device_admits_its_tool() {
        let grant = grant_for(&device_id(), &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant.clone()));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Ok(Admitted::Grant(&grant))
        );
    }

    #[test]
    fn a_wildcard_token_scope_covers_every_tool() {
        let scope = TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        };
        let frame = RemoteFrame {
            id: 7,
            mcp: Some(call("terminal.create")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        };
        assert!(
            matches!(
                admit(&frame, &device_id(), Some(&signing().verifying_key()), now_ms(), Transport::Console, &NonceLog::new()),
                Ok(Admitted::Token(scope)) if scope.token_id == "operator"
            ),
            "the operator scope is a wildcard, not the literal tool name `*`"
        );

        // And a narrower pattern still scopes: `files.*` covers files.read and not runs.exec.
        let narrowed = TokenScope {
            token_id: "narrow".to_owned(),
            device_id: device_id(),
            scopes: vec!["files.*".to_owned()],
            allow_destructive: false,
            expires_at_ms: None,
            claims: None,
        };
        let covered = RemoteFrame {
            id: 8,
            mcp: Some(call("files.read")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(TokenScope {
                token_id: narrowed.token_id.clone(),
                device_id: narrowed.device_id.clone(),
                scopes: narrowed.scopes.clone(),
                allow_destructive: false,
                expires_at_ms: None,
                claims: None,
            }),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        };
        assert!(admit(
            &covered,
            &device_id(),
            Some(&signing().verifying_key()),
            now_ms(),
            Transport::Console,
            &NonceLog::new()
        )
        .is_ok());
        let outside = RemoteFrame {
            id: 9,
            mcp: Some(call("runs.exec")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(narrowed),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        };
        assert_eq!(
            admit(
                &outside,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered)
        );
    }

    #[test]
    fn a_token_scope_that_predates_the_transaction_tools_still_begins_one() {
        let scope = TokenScope {
            token_id: "old".into(),
            device_id: device_id(),
            scopes: vec!["runs.exec".into()],
            allow_destructive: false,
            expires_at_ms: None,
            claims: None,
        };
        let frame = |name| RemoteFrame {
            id: 7,
            mcp: Some(call(name)),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope.clone()),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        };
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Token(_))
            ),
            "the control plane is never withheld"
        );
        assert_eq!(
            admit(
                &frame("files.write"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "a capability stays the scope's to grant"
        );
    }

    #[test]
    fn a_grant_that_predates_the_transaction_tools_still_begins_one() {
        let grant = grant_for(&device_id(), &["runs.exec"], now_ms() as u64 + 60_000);
        let frame = |name| remote_frame(call(name), Some(grant.clone()));
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Grant(_))
            ),
            "a grant minted before txn.* still groups its work"
        );
        assert_eq!(
            admit(
                &frame("files.write"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "the control plane does not widen the grant's named tools"
        );
    }

    #[test]
    fn a_grant_still_names_its_tools_exactly() {
        let grant = grant_for(&device_id(), &["files.*"], now_ms() as u64 + 60_000);
        let frame = |name| remote_frame(call(name), Some(grant.clone()));
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Grant(_))
            ),
            "the control plane is admitted"
        );
        assert_eq!(
            admit(
                &frame("files.read"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "the exact-name rule on this door is not widened into a glob"
        );
    }

    #[test]
    fn an_expired_token_scope_cannot_begin_a_transaction_beyond_the_clock_skew() {
        let scope = TokenScope {
            token_id: "dead".into(),
            device_id: device_id(),
            scopes: vec!["runs.exec".into()],
            allow_destructive: false,
            expires_at_ms: Some((now_ms() - CLOCK_SKEW_MS - 1) as u64),
            claims: None,
        };
        let frame = RemoteFrame {
            id: 7,
            mcp: Some(call("txn.begin")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        };
        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::Expired),
            "the control plane does not outlive the token"
        );
    }

    #[test]
    fn a_frame_with_no_grant_is_refused_by_name() {
        let frame = remote_frame(call("state.get"), None);

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::NoGrant)
        );
    }

    #[test]
    fn a_grant_signed_by_another_key_is_refused() {
        let other = SigningKey::from_bytes(&[0x77; 32]);
        let grant = signed_by(
            &other,
            Grant {
                device_id: device_id(),
                tools: vec!["state.get".to_owned()],
                expires_at_ms: now_ms() as u64 + 60_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        );
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::BadSignature)
        );
    }

    #[test]
    fn a_grant_for_another_device_is_refused() {
        let grant = grant_for(&"cd".repeat(32), &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::DeviceMismatch)
        );
    }

    #[test]
    fn an_expired_grant_is_refused_and_the_skew_does_not_revive_it() {
        let stale = grant_for(&device_id(), &["state.get"], (now_ms() - 600_000) as u64);
        let frame = remote_frame(call("state.get"), Some(stale));
        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::Expired)
        );

        // Inside the skew: the console's clock may be ahead of this device's, so a grant that has
        // just expired by the device's reading is still admitted. The window is the deliberate
        // cost of two clocks, and it never widens the tools.
        let recent = grant_for(&device_id(), &["state.get"], (now_ms() - 60_000) as u64);
        let frame = remote_frame(call("state.get"), Some(recent));
        assert!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            )
            .is_ok(),
            "a minute past the stated expiry is inside the five-minute allowance"
        );
    }

    #[test]
    fn a_tool_outside_the_grant_is_refused_by_name() {
        let grant = grant_for(&device_id(), &["files.read"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered)
        );
    }

    #[test]
    fn a_method_that_names_no_tool_is_admitted_by_a_live_grant_alone() {
        let grant = grant_for(&device_id(), &["files.read"], now_ms() as u64 + 60_000);
        for mcp in [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ] {
            let frame = remote_frame(mcp.clone(), Some(grant.clone()));
            assert!(
                admit(
                    &frame,
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                )
                .is_ok(),
                "{mcp}"
            );
        }
    }

    #[test]
    fn a_frame_proof_for_one_request_is_refused_at_another_and_admitted_for_its_own() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let first = call("state.get");
        let second = call("files.list");
        let credential = signed_principal_bound_to(
            &target,
            Role::Operator,
            None,
            &crate::principal::RequestBinding::Mcp(&first),
        );
        let admit = |request: Value| {
            let frame = door_frame(request, Some(credential.clone()));
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            )
            .map(|admitted| matches!(admitted, Admitted::Principal(_)))
        };

        assert_eq!(
            admit(second),
            Err(GrantRefusal::PrincipalDenied("request_mismatch")),
            "a proof for one frame never authorizes another"
        );
        assert_eq!(
            admit(first.clone()),
            Ok(true),
            "a mismatch consumes no nonce: the proof is still good for its own request"
        );
        assert_eq!(
            admit(first),
            Err(GrantRefusal::PrincipalDenied("replay")),
            "and only once"
        );
    }

    #[test]
    fn a_principal_frame_without_its_request_is_refused_as_malformed() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        frame.mcp = None;

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("malformed")),
            "no request in the frame means nothing to bind the proof to: refuse, never admit unbound"
        );
    }

    #[test]
    fn a_frame_with_both_a_grant_and_an_assertion_is_refused_as_malformed() {
        let target = format!("mcp:{}", device_id());
        let mut frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        frame.grant = Some(grant_for(
            &device_id(),
            &["state.get"],
            now_ms() as u64 + 60_000,
        ));
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &pin, &replay);

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("malformed")),
            "two authorities in one frame are never read twice or first-wins"
        );
    }

    #[test]
    fn a_legacy_frame_is_admitted_exactly_as_before_with_the_flag_on() {
        let grant = grant_for(&device_id(), &["state.get"], now_ms() as u64 + 60_000);
        let mut frame = remote_frame(call("state.get"), Some(grant.clone()));
        frame.principal = None;
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Ok(Admitted::Grant(&grant))
        );
    }

    #[test]
    fn a_token_scope_on_the_mesh_is_still_refused_and_an_assertion_is_not() {
        let scope = TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        };
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut token_frame = door_frame(call("state.get"), None);
        token_frame.token = Some(scope);
        assert_eq!(
            admit_with_principal(
                &token_frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Mesh,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::NoGrant),
            "an unsigned token scope is still console-only"
        );

        let credential = signed_principal(&target, Role::Operator, None);
        let frame = door_frame(call("state.get"), Some(credential));
        let admitted = admit_with_principal(
            &frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Mesh,
            &NonceLog::new(),
            Some(&door),
        )
        .expect("a signed assertion is self-authenticating on the mesh");
        assert!(matches!(admitted, Admitted::Principal(_)));
    }

    #[test]
    fn an_assertion_is_admitted_once_and_a_replay_is_refused_once() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        let admit = || {
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            )
        };
        assert!(matches!(admit(), Ok(Admitted::Principal(_))));
        assert_eq!(admit(), Err(GrantRefusal::PrincipalDenied("replay")));
    }

    #[test]
    fn a_member_is_refused_at_the_admin_door_even_with_a_signed_assertion() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("ops:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Member, None)),
        );
        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("role_denied"))
        );
    }

    #[test]
    fn a_frame_without_verification_ignores_the_new_member() {
        let mut frame = remote_frame(
            call("state.get"),
            Some(grant_for(
                &device_id(),
                &["state.get"],
                now_ms() as u64 + 60_000,
            )),
        );
        frame.principal = Some(signed_principal(
            &format!("mcp:{}", device_id()),
            Role::Operator,
            None,
        ));
        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                None,
            ),
            Ok(Admitted::Grant(frame.grant.as_ref().expect("the grant"))),
            "flag off: an old device sees only the grant it understands"
        );
    }

    // ---- C1-5: assertion epoch and revocation ----

    /// A frame carrying only a principal credential, for the epoch cases.
    fn principal_frame(_target: &str, credential: PrincipalCredential) -> RemoteFrame {
        door_frame(call("state.get"), Some(credential))
    }

    /// One admission of a credential at the door, with a fresh replay log.
    fn admit_credential<'a>(
        frame: &'a RemoteFrame,
        target: &str,
        pin: &crate::node::WorkspacePin,
    ) -> Result<Admitted<'a>, GrantRefusal> {
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(target, pin, &replay);
        admit_with_principal(
            frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Console,
            &NonceLog::new(),
            Some(&door),
        )
    }

    #[test]
    fn an_assertion_above_the_pin_raises_it_and_below_it_is_stale() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // A higher epoch is a fact the root signed: admitted, and it moves the floor.
        let pin = crate::node::current_pin().expect("pinned");
        let frame = principal_frame(
            &target,
            signed_principal_with_epoch(
                &target,
                Role::Operator,
                None,
                DOOR_NOW,
                7,
                DOOR_NOW + 60_000,
            ),
        );
        let raised = admit_credential(&frame, &target, &pin);
        assert!(
            matches!(raised, Ok(Admitted::Principal(_))),
            "a higher signed epoch is admitted"
        );
        assert_eq!(
            crate::node::current_pin().expect("pinned").grant_epoch(),
            7,
            "the root-signed epoch raises the pin"
        );

        // The same assertion shape one epoch lower is stale, and never lowers the floor.
        let pin = crate::node::current_pin().expect("pinned");
        let frame = principal_frame(
            &target,
            signed_principal_with_epoch(
                &target,
                Role::Operator,
                None,
                DOOR_NOW,
                6,
                DOOR_NOW + 60_000,
            ),
        );
        let stale = admit_credential(&frame, &target, &pin);
        assert_eq!(stale, Err(GrantRefusal::PrincipalDenied("stale_epoch")));
        assert_eq!(crate::node::current_pin().expect("pinned").grant_epoch(), 7);
    }

    #[test]
    fn an_offline_device_keeps_its_pin_until_the_next_signed_fact() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // No signed fact arrives: two presentations of an epoch-5 assertion are admitted and the
        // pin never moves. The residual is documented, not fixed: this device accepts the
        // credential until its own expiry (plus skew), not until the revocation.
        for _ in 0..2 {
            let pin = crate::node::current_pin().expect("pinned");
            assert!(matches!(
                admit_credential(
                    &principal_frame(
                        &target,
                        signed_principal_with_epoch(
                            &target,
                            Role::Operator,
                            None,
                            DOOR_NOW,
                            5,
                            DOOR_NOW + 60_000
                        ),
                    ),
                    &target,
                    &pin,
                ),
                Ok(Admitted::Principal(_))
            ));
            assert_eq!(crate::node::current_pin().expect("pinned").grant_epoch(), 5);
        }
    }

    #[test]
    fn a_revoked_principal_is_refused_within_the_max_ttl() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // The assertion was minted before the revocation and is still unexpired at the maximum
        // TTL; once the signed fact raises the pin, the same credential is refused as stale.
        let credential = signed_principal_with_epoch(
            &target,
            Role::Operator,
            None,
            DOOR_NOW,
            5,
            // The helper issues at `DOOR_NOW - 1_000`: this is exactly the maximum TTL, and the
            // credential is still unexpired at `DOOR_NOW`.
            DOOR_NOW - 1_000 + summrise_protocol::MAX_ASSERTION_TTL_MS,
        );
        crate::node::raise_pin(&workspace(), 6, DOOR_NOW);
        let pin = crate::node::current_pin().expect("pinned");
        assert_eq!(
            admit_credential(&principal_frame(&target, credential), &target, &pin),
            Err(GrantRefusal::PrincipalDenied("stale_epoch")),
            "revocation wins over the credential's remaining lifetime"
        );
    }

    /// P3-3's rule is unchanged: a token carries no epoch, so it neither reads nor raises the pin.
    #[test]
    fn a_token_above_the_pin_is_admitted_without_raising_it() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 9));
        let pin = crate::node::current_pin().expect("pinned");
        let mut frame = door_frame(call("state.get"), None);
        frame.token = Some(TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        });
        assert!(matches!(
            admit_credential(&frame, &format!("mcp:{}", device_id()), &pin),
            Ok(Admitted::Token(_))
        ));
        assert_eq!(
            crate::node::current_pin().expect("pinned").grant_epoch(),
            9,
            "an unsigned token never raises the pin"
        );
    }
}
