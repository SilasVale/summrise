//! The one admission pass: a frame and its grant, admitted once for every transport.
//!
//! Two transports deliver the same frame and both must reach the same decision about it, so the
//! decision lives here, in one function: the signature against the console key, the device the
//! grant names, its expiry with the clock-skew allowance, and the tool a `tools/call` asks for.

use ed25519_dalek::{Signature, VerifyingKey};

use summrise_core::grant::{self, CLOCK_SKEW_MS};

use super::{
    admit_max_age, admit_principal, c4_epoch_confirm_enabled, grant_key_from_process,
    requested_tool, Admitted, GrantRefusal, NonceLog, PrincipalDoor, RemoteFrame,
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

/// Whether a control-state fact's signature verifies under `key` (its 128-hex
/// signature over the canonical message), the console channel's decode.
fn control_signature_valid(
    control: &summrise_protocol::ControlStateV1,
    key: &VerifyingKey,
) -> bool {
    if control.signature.len() != 128 {
        return false;
    }
    let mut raw = [0u8; 64];
    for (index, pair) in control
        .signature
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
    {
        let text = std::str::from_utf8(pair)
            .ok()
            .and_then(|text| u8::from_str_radix(text, 16).ok());
        let Some(byte) = text else {
            return false;
        };
        raw[index] = byte;
    }
    key.verify_strict(
        control.canonical_message().as_bytes(),
        &Signature::from_bytes(&raw),
    )
    .is_ok()
}

/// Whether the frame is a control-only frame: a control-state fact and nothing else - no
/// call, no subscription, no authority, no trace, no revocation snapshot, no entry relay.
/// The console's control rule drops a frame carrying a fact beside any other member whole;
/// this pass keeps the same boundary on the mesh, reading the call's authority instead of
/// pulling a fact out of a frame that also carries a call.
fn control_only(frame: &RemoteFrame) -> bool {
    frame.control.is_some()
        && frame.mcp.is_none()
        && frame.subscribe.is_none()
        && frame.events.is_none()
        && frame.unsubscribe.is_none()
        && frame.grant.is_none()
        && frame.token.is_none()
        && frame.principal.is_none()
        && frame.trace.is_none()
        && frame.revocations.is_none()
        && frame.entry.is_none()
        && frame.entry_stream.is_none()
        && frame.entry_stream_up.is_none()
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
            frame.subkey.as_ref(),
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
    // The control authority (C5b M3, M5 P7): a control-only frame — the epoch statement a
    // control device broadcasts when it boots, bumps the epoch or answers a reconnect,
    // carrying no call and no other member — is admitted the way the grant branch below
    // admits a grant: the signature is checked with the key the frame's certificate chain
    // names (the pinned root with no certificate, else the epoch subkey, never both, and a
    // present-but-broken chain is the one closed `BadSignature` refusal, never a silent
    // fallback to the root), and a verified fact confirms the epoch pin for its workspace,
    // the console channel's `handle_control` decision on this pass. A verified control-only
    // frame is then `Admitted::Control` (M5 P7, D3): it carries no call, so the transports
    // give it no answer and no refusal audit row — it was admitted, not denied. A forged or
    // broken fact is still `BadSignature` and takes the refusal path. A fact beside a call,
    // a grant, a principal or any other member is not this branch's business: the console's
    // control rule drops such a frame whole, and the token/grant/principal arms keep their
    // own paths, unchanged.
    if control_only(frame) {
        // Without a key the fact cannot be verified: closed refusal, never a silent confirm.
        let Some(root) = key else {
            return Err(GrantRefusal::BadSignature);
        };
        let control = frame.control.as_ref().expect("control_only checked a fact");
        let verifying = grant_key_from_process(
            root,
            frame.subkey.as_ref(),
            control.grant_epoch,
            now_ms.max(0) as u64,
        )?;
        if !control_signature_valid(control, &verifying) {
            return Err(GrantRefusal::BadSignature);
        }
        // A fact naming another workspace confirms nothing here, by the console channel's
        // rule; a verified control-only frame that confirms nothing is still not a call.
        if crate::node::current_pin()
            .map(|pin| pin.workspace() == control.workspace)
            .unwrap_or(true)
        {
            crate::node::confirm_pin(
                &control.workspace,
                control.grant_epoch,
                now_ms.max(0) as u64,
            );
        }
        return Ok(Admitted::Control);
    }
    admit_grant_with_tool(
        frame,
        device_id,
        key,
        now_ms,
        nonces,
        frame.mcp.as_ref().and_then(requested_tool),
    )
}

/// The grant branch of the one admission pass, with the tool it must cover named by
/// the caller.
///
/// Extracted (C5a-S3) so the mesh stream admission (`admit_mesh_stream`) runs the
/// identical grant checks — signature, device, expiry, epoch, nonce — with the
/// stream's tool (`terminal.read`) in place of an MCP frame's requested tool. The
/// principal branch is not shared this way: a stream's holder proof binds the
/// HTTP-shaped open binding, never a synthesized MCP request.
pub(crate) fn admit_grant_with_tool<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    nonces: &NonceLog,
    tool: Option<&str>,
) -> Result<Admitted<'a>, GrantRefusal> {
    let envelope = frame.grant.as_ref().ok_or(GrantRefusal::NoGrant)?;
    // The channel itself is authenticated by this device's registration token; the pinned key adds
    // a signature over console frames. A build without a usable key must not lose the channel (that
    // is a permission limit the operator asked not to have), so an unpinned build trusts the
    // transport it already authenticated.
    if let Some(root) = key {
        // The key this signature is checked with: the pinned root when no certificate rides beside
        // the grant, else the epoch subkey the certificate's chain names under the deployment
        // floor. A broken chain is the one closed signature refusal, never a fallback to the root;
        // the certificate must name the grant's own epoch, which is why a legacy epoch-0 grant is
        // root-only (the mint never subkey-signs one).
        let verifying = grant_key_from_process(
            root,
            frame.subkey.as_ref(),
            envelope.grant.grant_epoch,
            now_ms.max(0) as u64,
        )?;
        grant::verify(&envelope.grant, &envelope.signature, &verifying)
            .map_err(|_| GrantRefusal::BadSignature)?;
    }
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
    if let Some(tool) = tool {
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
        principal_root, remote_frame, served_request, signed_by, signed_principal,
        signed_principal_bound_to, signed_principal_signed_by, signed_principal_with_epoch,
        signing, workspace, DOOR_NOW,
    };
    use super::*;

    use ed25519_dalek::{Signer as _, SigningKey};
    use serde_json::{json, Value};

    use summrise_core::grant::Grant;
    use summrise_protocol::{GrantEnvelope, PrincipalCredential, Role, TokenScope};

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

    // -------------------------------------------------------------------------------------------
    // The certificate beside the grant (C5b M1 Step 2, verify side). The certificate rides on the
    // frame: the door chain-checks it against the same pinned root at the grant's own epoch under
    // the process floor, then checks the grant's signature with the key the chain names. No
    // certificate is the root path, exactly as before; a present-but-broken certificate is the one
    // closed signature refusal, never a silent fallback to the root.
    // -------------------------------------------------------------------------------------------

    const GRANT_SUBKEY_SEED: [u8; 32] = [0x62; 32];

    fn grant_subkey() -> SigningKey {
        SigningKey::from_bytes(&GRANT_SUBKEY_SEED)
    }

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A grant of `tools` at `grant_epoch` signed by the subkey, with that subkey's certificate
    /// issued by `certificate_root` at `issued_at_ms`.
    fn subkey_signed_grant(
        certificate_root: &SigningKey,
        grant_epoch: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
        mcp_tools: &[&str],
    ) -> (GrantEnvelope, summrise_protocol::SubkeyCertificate) {
        use ed25519_dalek::Signer as _;

        let grant = Grant {
            device_id: device_id(),
            tools: mcp_tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch,
        };
        let signature =
            grant_subkey().sign(summrise_core::grant::canonical_message(&grant).as_bytes());
        let certificate = summrise_protocol::sign_subkey(
            certificate_root,
            grant_epoch,
            &grant_subkey().verifying_key(),
            issued_at_ms,
        );
        (
            GrantEnvelope {
                grant,
                signature: hex_of(&signature.to_bytes()),
            },
            certificate,
        )
    }

    fn admit_grant(frame: &RemoteFrame) -> Result<Admitted<'_>, GrantRefusal> {
        admit(
            frame,
            &device_id(),
            Some(&signing().verifying_key()),
            now_ms(),
            Transport::Console,
            &NonceLog::new(),
        )
    }

    #[test]
    fn a_subkey_signed_grant_with_its_certificate_is_admitted() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 2));
        let now = now_ms().max(0) as u64;
        let (envelope, certificate) = subkey_signed_grant(
            &signing(),
            2,
            now.saturating_sub(1_000),
            now + 60_000,
            &["state.get"],
        );
        let mut frame = remote_frame(call("state.get"), Some(envelope.clone()));
        frame.subkey = Some(certificate);

        match admit_grant(&frame) {
            Ok(Admitted::Grant(admitted)) => {
                assert_eq!(
                    admitted.grant, envelope.grant,
                    "the admitted document is the one the subkey signed"
                );
            }
            other => panic!("a chained subkey grant is admitted, got {other:?}"),
        }
    }

    #[test]
    fn a_broken_certificate_beside_a_grant_is_the_closed_signature_refusal() {
        let now = now_ms().max(0) as u64;
        let other_root = SigningKey::from_bytes(&[0x63; 32]);
        let issued = now.saturating_sub(1_000);
        // Each case is a certificate the device may not believe; the signed grant is intact.
        let cases = [
            ("signed by another root", {
                let (envelope, certificate) =
                    subkey_signed_grant(&other_root, 2, issued, now + 60_000, &["state.get"]);
                (envelope, certificate)
            }),
            ("the certificate names another epoch", {
                let (envelope, _) =
                    subkey_signed_grant(&signing(), 2, issued, now + 60_000, &["state.get"]);
                let certificate = summrise_protocol::sign_subkey(
                    &signing(),
                    3,
                    &grant_subkey().verifying_key(),
                    issued,
                );
                (envelope, certificate)
            }),
            ("an expired certificate", {
                let (envelope, certificate) =
                    subkey_signed_grant(&signing(), 2, 0, now + 60_000, &["state.get"]);
                (envelope, certificate)
            }),
        ];
        for (label, (envelope, certificate)) in cases {
            let mut frame = remote_frame(call("state.get"), Some(envelope));
            frame.subkey = Some(certificate);
            assert_eq!(
                admit_grant(&frame).err(),
                Some(GrantRefusal::BadSignature),
                "{label}: refused by the one closed code, never checked against the root"
            );
        }
    }

    #[test]
    fn a_certificate_beside_a_legacy_grant_is_refused() {
        let now = now_ms().max(0) as u64;
        // The mint root-signs legacy epoch-0 grants and never subkey-signs one, so a certificate
        // next to an epoch-0 grant is not a shape this system produces: refuse it, never fall back.
        let (mut envelope, certificate) = subkey_signed_grant(
            &signing(),
            2,
            now.saturating_sub(1_000),
            now + 60_000,
            &["state.get"],
        );
        envelope.grant.grant_epoch = 0;
        let mut frame = remote_frame(call("state.get"), Some(envelope));
        frame.subkey = Some(certificate);

        assert_eq!(admit_grant(&frame).err(), Some(GrantRefusal::BadSignature));
    }

    #[test]
    fn a_root_signed_grant_with_a_certificate_beside_it_is_refused() {
        let now = now_ms().max(0) as u64;
        // The console root-signed this one; a certificate on the frame claims a subkey signed it,
        // so the signature is checked against the subkey and fails. The root key is not tried a
        // second time: a frame that claims a chain is bound by it.
        let grant = summrise_core::grant::Grant {
            device_id: device_id(),
            tools: vec!["state.get".to_owned()],
            expires_at_ms: now + 60_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 2,
        };
        let root_signed = signed_by(&signing(), grant);
        let certificate = summrise_protocol::sign_subkey(
            &signing(),
            2,
            &grant_subkey().verifying_key(),
            now.saturating_sub(1_000),
        );
        let mut frame = remote_frame(call("state.get"), Some(root_signed));
        frame.subkey = Some(certificate);

        assert_eq!(admit_grant(&frame).err(), Some(GrantRefusal::BadSignature));
    }

    /// Everything after the signature is the pass it always was: a chained subkey changes the key
    /// the bytes are checked with, never the device, the tool list or the expiry.
    #[test]
    fn a_chained_subkey_grant_keeps_the_scope_and_expiry_rules() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 2));
        let now = now_ms().max(0) as u64;

        // A live chained grant for `files.read` does not cover a call to another tool.
        let (envelope, certificate) = subkey_signed_grant(
            &signing(),
            2,
            now.saturating_sub(1_000),
            now + 60_000,
            &["files.read"],
        );
        let mut frame = remote_frame(call("state.get"), Some(envelope));
        frame.subkey = Some(certificate);
        assert_eq!(
            admit_grant(&frame).err(),
            Some(GrantRefusal::ToolNotCovered)
        );

        // An expired chained grant is refused as expired: the signature is not the whole admission.
        // It must be past the expiry *and* the clock-skew allowance the door gives every grant.
        let (envelope, certificate) = subkey_signed_grant(
            &signing(),
            2,
            now.saturating_sub(1_000),
            now.saturating_sub((CLOCK_SKEW_MS as u64).saturating_add(1_000)),
            &["state.get"],
        );
        let mut frame = remote_frame(call("state.get"), Some(envelope));
        frame.subkey = Some(certificate);
        assert_eq!(admit_grant(&frame).err(), Some(GrantRefusal::Expired));
    }

    // -------------------------------------------------------------------------------------------
    // The certificate beside the assertion (C5b M1 Step 7, target door side). The certificate
    // rides on the frame top level (`Frame.subkey`); the door chain-checks it against the same
    // pinned root at the assertion's own grant epoch under the door's floor, then checks the
    // assertion signature with the key the chain names - exclusively. No certificate is the
    // root path, exactly as before; a present-but-broken certificate is the one closed
    // `bad_signature` refusal, never a silent fallback to the root, and it consumes no nonce.
    // -------------------------------------------------------------------------------------------

    const ASSERTION_SUBKEY_SEED: [u8; 32] = [0x64; 32];
    const ATTACKER_SEED: [u8; 32] = [0x65; 32];

    fn assertion_subkey() -> SigningKey {
        SigningKey::from_bytes(&ASSERTION_SUBKEY_SEED)
    }

    fn attacker_key() -> SigningKey {
        SigningKey::from_bytes(&ATTACKER_SEED)
    }

    fn assertion_certificate(
        issuer: &SigningKey,
        epoch: u64,
        issued_at_ms: u64,
    ) -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(
            issuer,
            epoch,
            &assertion_subkey().verifying_key(),
            issued_at_ms,
        )
    }

    /// An assertion signed by `signer` at `grant_epoch`, with the holder proof bound to the
    /// request every frame-door test serves.
    fn credential_signed_at(
        signer: &SigningKey,
        target: &str,
        role: Role,
        grant_epoch: u64,
    ) -> PrincipalCredential {
        signed_principal_signed_by(
            signer,
            target,
            role,
            None,
            DOOR_NOW,
            grant_epoch,
            DOOR_NOW + 60_000,
            &crate::principal::RequestBinding::Mcp(&served_request()),
        )
    }

    fn subkey_signed_credential(target: &str, role: Role, grant_epoch: u64) -> PrincipalCredential {
        credential_signed_at(&assertion_subkey(), target, role, grant_epoch)
    }

    fn admit_principal_frame<'a>(
        frame: &'a RemoteFrame,
        door: &PrincipalDoor<'_>,
    ) -> Result<Admitted<'a>, GrantRefusal> {
        admit_with_principal(
            frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Mesh,
            &NonceLog::new(),
            Some(door),
        )
    }

    fn chained_frame(credential: PrincipalCredential) -> RemoteFrame {
        let mut frame = door_frame(call("state.get"), Some(credential));
        frame.subkey = Some(assertion_certificate(
            &principal_root(),
            1,
            DOOR_NOW - 1_000,
        ));
        frame
    }

    #[test]
    fn a_chained_subkey_assertion_is_admitted_at_the_target_door() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = chained_frame(subkey_signed_credential(&target, Role::Operator, 1));
        assert!(
            matches!(
                admit_principal_frame(&frame, &door),
                Ok(Admitted::Principal(_))
            ),
            "the certificate chains to the pinned root at the assertion's epoch"
        );

        // The chain changes only the key the signature is checked with; the role gate on the
        // door is the same pass it always was.
        let ops_target = format!("ops:{}", device_id());
        let member_replay = crate::principal::ReplayLog::new();
        let ops_door = principal_door(&ops_target, &pin, &member_replay);
        let member = chained_frame(subkey_signed_credential(&ops_target, Role::Member, 1));
        assert_eq!(
            admit_principal_frame(&member, &ops_door),
            Err(GrantRefusal::PrincipalDenied("role_denied")),
            "a chained member is still refused at the admin door"
        );
    }

    #[test]
    fn a_forged_certificate_is_refused_and_consumes_no_nonce() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let credential = subkey_signed_credential(&target, Role::Operator, 1);

        // The same proof, first under a certificate the attacker signed over the subkey's key:
        // the chain is refused before the verifier runs.
        let mut forged = door_frame(call("state.get"), Some(credential.clone()));
        forged.subkey = Some(assertion_certificate(&attacker_key(), 1, DOOR_NOW - 1_000));
        assert_eq!(
            admit_principal_frame(&forged, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature")),
            "a self-signed certificate names no authority"
        );

        // The same credential and proof under the true certificate is admitted, which is only
        // possible if the refusal above consumed no replay nonce.
        let good = chained_frame(credential);
        assert!(
            matches!(
                admit_principal_frame(&good, &door),
                Ok(Admitted::Principal(_))
            ),
            "the proof survives its forged presentation"
        );
    }

    #[test]
    fn an_expired_certificate_beside_an_assertion_is_refused() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut frame = door_frame(
            call("state.get"),
            Some(subkey_signed_credential(&target, Role::Operator, 1)),
        );
        frame.subkey = Some(assertion_certificate(
            &principal_root(),
            1,
            DOOR_NOW - summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1,
        ));
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature")),
            "the assertion is fresh; the certificate is not"
        );
    }

    #[test]
    fn a_revoked_epoch_certificate_is_refused_at_the_target_door() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let mut door = principal_door(&target, &pin, &replay);
        door.subkey_min_epoch = 2;
        let frame = chained_frame(subkey_signed_credential(&target, Role::Operator, 1));
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature")),
            "chain, signature and assertion are true; the floor revokes the epoch"
        );
    }

    #[test]
    fn the_principal_door_floor_is_the_process_floor() {
        let _guard = crate::node::process_floor_for_test(9);
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = PrincipalDoor::new(&target, &replay, Some(principal_root().verifying_key()));
        assert_eq!(
            door.subkey_min_epoch, 9,
            "the door reads the process floor, not only the deployment env"
        );
    }

    #[test]
    fn the_principal_door_floor_is_the_higher_of_env_and_persisted() {
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        {
            let _guard = crate::node::process_floor_with_env_for_test(9, Some("4"));
            let door = PrincipalDoor::new(&target, &replay, None);
            assert_eq!(
                door.subkey_min_epoch, 9,
                "a persisted learned floor of 9 wins over an env floor of 4"
            );
        }
        {
            let _guard = crate::node::process_floor_with_env_for_test(4, Some("9"));
            let door = PrincipalDoor::new(&target, &replay, None);
            assert_eq!(
                door.subkey_min_epoch, 9,
                "an env floor of 9 wins over a persisted floor of 4"
            );
        }
        {
            let _guard = crate::node::process_floor_with_env_for_test(9, Some("not-an-epoch"));
            let door = PrincipalDoor::new(&target, &replay, None);
            assert_eq!(
                door.subkey_min_epoch, 9,
                "a malformed env still revokes nothing and never lowers the persisted floor"
            );
        }
    }

    #[test]
    fn a_persisted_floor_refuses_a_stale_principal_after_a_restart() {
        let dir = crate::test_support::TempDir::new("m5-p6-persisted-floor");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let identity = summrise_mesh::Identity::generate();
        let credential = crate::node::WorkspacePin::from_credential(&workspace(), 5);
        let seeded = crate::node::load_or_seed(&data, &identity, Some(&credential), 1_000)
            .expect("the pin file seeds from the credential");
        assert_eq!(seeded.floor, 5);
        let store = crate::node::PinStore::new(&data, identity.clone());
        let mut raised = seeded.pin.clone();
        assert!(
            crate::node::raise_pin_with(&mut raised, &store, &workspace(), 9, 2_000)
                .expect("the raised pin persists"),
            "a signed higher epoch moves and persists the pin"
        );
        let restarted = crate::node::load_or_seed(&data, &identity, Some(&credential), 3_000)
            .expect("the persisted pin file reloads on the next start");
        assert_eq!(
            restarted.floor, 9,
            "the learned floor survives the restart in the pin file"
        );

        let _guard = crate::node::process_floor_for_test(restarted.floor);
        crate::node::seed_pin(restarted.pin.expect("the restart restores the pin"));
        let target = format!("mcp:{}", device_id());

        {
            let replay = crate::principal::ReplayLog::new();
            let door = PrincipalDoor::new(&target, &replay, Some(principal_root().verifying_key()));
            assert_eq!(
                door.subkey_min_epoch, 9,
                "the reopened door reads the floor the restart restored"
            );
            let mut frame = door_frame(
                call("state.get"),
                Some(subkey_signed_credential(&target, Role::Operator, 8)),
            );
            frame.subkey = Some(assertion_certificate(
                &principal_root(),
                8,
                DOOR_NOW - 1_000,
            ));
            assert_eq!(
                admit_principal_frame(&frame, &door),
                Err(GrantRefusal::PrincipalDenied("bad_signature")),
                "an epoch-8 certificate is revoked by the persisted floor of 9"
            );
        }

        let replay = crate::principal::ReplayLog::new();
        let door = PrincipalDoor::new(&target, &replay, Some(principal_root().verifying_key()));
        let mut frame = door_frame(
            call("state.get"),
            Some(subkey_signed_credential(&target, Role::Operator, 9)),
        );
        frame.subkey = Some(assertion_certificate(
            &principal_root(),
            9,
            DOOR_NOW - 1_000,
        ));
        assert!(
            matches!(
                admit_principal_frame(&frame, &door),
                Ok(Admitted::Principal(_))
            ),
            "the epoch at the persisted floor is admitted"
        );
    }

    #[test]
    fn a_certificate_for_another_epoch_than_the_assertion_is_refused() {
        let pin = pinned_workspace();
        let target = format!("mcp:{}", device_id());
        let cases = [
            ("certificate one epoch above the assertion", 1, 2),
            ("certificate one epoch below the assertion", 2, 1),
        ];
        for (label, grant_epoch, certificate_epoch) in cases {
            let replay = crate::principal::ReplayLog::new();
            let door = principal_door(&target, &pin, &replay);
            let mut frame = door_frame(
                call("state.get"),
                Some(subkey_signed_credential(
                    &target,
                    Role::Operator,
                    grant_epoch,
                )),
            );
            frame.subkey = Some(assertion_certificate(
                &principal_root(),
                certificate_epoch,
                DOOR_NOW - 1_000,
            ));
            assert_eq!(
                admit_principal_frame(&frame, &door),
                Err(GrantRefusal::PrincipalDenied("bad_signature")),
                "{label}"
            );
        }
    }

    #[test]
    fn a_root_signed_assertion_with_a_certificate_beside_it_is_refused() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        // The root signed this assertion and a true certificate rides beside it: the frame
        // claims a subkey signed, so the signature is checked under the subkey and fails.
        // The root is not tried a second time: a frame that claims a chain is bound by it.
        let frame = chained_frame(signed_principal(&target, Role::Operator, None));
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature"))
        );
    }

    #[test]
    fn an_attacker_signed_assertion_with_a_forged_certificate_is_refused() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut frame = door_frame(
            call("state.get"),
            Some(credential_signed_at(
                &attacker_key(),
                &target,
                Role::Operator,
                1,
            )),
        );
        // The certificate claims the attacker's own key is the epoch subkey, root-signed by
        // the attacker: the root signature check refuses it before anything else is read.
        frame.subkey = Some(summrise_protocol::sign_subkey(
            &attacker_key(),
            1,
            &attacker_key().verifying_key(),
            DOOR_NOW - 1_000,
        ));
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature"))
        );
    }

    #[test]
    fn a_subkey_signed_assertion_without_its_certificate_is_refused() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(subkey_signed_credential(&target, Role::Operator, 1)),
        );
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature")),
            "no certificate is the root path, and the root did not sign this"
        );
    }

    #[test]
    fn a_root_signed_assertion_without_a_certificate_is_admitted_as_before() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        assert!(
            matches!(
                admit_principal_frame(&frame, &door),
                Ok(Admitted::Principal(_))
            ),
            "the pre-subkey shape is byte-identical and still admitted"
        );
    }

    #[test]
    fn a_certificate_without_a_pinned_root_is_refused_without_panicking() {
        let pin = pinned_workspace();
        let target = format!("mcp:{}", device_id());

        // A certificate with no anchor cannot chain anywhere: the one closed refusal.
        let replay = crate::principal::ReplayLog::new();
        let mut door = principal_door(&target, &pin, &replay);
        door.root_key = None;
        let frame = chained_frame(subkey_signed_credential(&target, Role::Operator, 1));
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature"))
        );

        // And with neither anchor nor certificate the verifier refuses exactly as it did
        // before certificates existed.
        let replay = crate::principal::ReplayLog::new();
        let mut door = principal_door(&target, &pin, &replay);
        door.root_key = None;
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        assert_eq!(
            admit_principal_frame(&frame, &door),
            Err(GrantRefusal::PrincipalDenied("bad_signature"))
        );
    }

    #[test]
    fn a_frame_with_a_malformed_certificate_is_refused_at_parse() {
        // The frame's own deserialization shape-checks the certificate, so a malformed one
        // never reaches a door that might read it leniently.
        for subkey in [
            json!("junk"),
            json!({ "epoch": 1 }),
            json!({ "epoch": "one" }),
        ] {
            let mut value =
                serde_json::to_value(door_frame(call("state.get"), None)).expect("a frame value");
            value["subkey"] = subkey.clone();
            assert!(
                serde_json::from_value::<RemoteFrame>(value).is_err(),
                "{subkey} is not a certificate shape"
            );
        }

        let mut frame = door_frame(call("state.get"), None);
        let certificate = assertion_certificate(&principal_root(), 1, DOOR_NOW - 1_000);
        frame.subkey = Some(certificate.clone());
        let parsed: RemoteFrame =
            serde_json::from_value(serde_json::to_value(&frame).expect("a frame value"))
                .expect("a well-shaped certificate parses");
        assert_eq!(parsed.subkey, Some(certificate));
    }
    // -------------------------------------------------------------------------------------------
    // The control authority (C5b M3, M5 P7): a control-state fact carried alone is
    // chain-checked and confirmed like the console channel confirms it, then admitted as
    // `Admitted::Control` — it carries no call, so it gets no answer and no refusal audit row
    // (D3). A present-but-broken chain is BadSignature and confirms nothing; a fact beside a
    // grant is not this branch's business.
    // -------------------------------------------------------------------------------------------

    const CONTROL_SUBKEY_SEED: [u8; 32] = [0x64; 32];

    fn control_subkey() -> SigningKey {
        SigningKey::from_bytes(&CONTROL_SUBKEY_SEED)
    }

    fn signed_control_fact(
        signer: &SigningKey,
        epoch: u64,
        workspace_id: &str,
    ) -> summrise_protocol::ControlStateV1 {
        let mut control =
            summrise_protocol::ControlStateV1::new(workspace_id, epoch, DOOR_NOW, &"00".repeat(64))
                .expect("a fact");
        let signature = signer.sign(control.canonical_message().as_bytes());
        control.signature = {
            let mut hex = String::with_capacity(128);
            for byte in signature.to_bytes() {
                hex.push_str(&format!("{byte:02x}"));
            }
            hex
        };
        control
    }

    fn control_frame(
        fact: summrise_protocol::ControlStateV1,
        certificate: Option<summrise_protocol::SubkeyCertificate>,
    ) -> RemoteFrame {
        let mut frame = door_frame(call("state.get"), None);
        // A control frame carries no call: the same shape the console channel's c4
        // broadcast sends and `handle_control` accepts.
        frame.mcp = None;
        frame.control = Some(fact);
        frame.subkey = certificate;
        frame
    }

    /// A frame that hides a control fact beside a call: the console's control rule drops
    /// this whole, so the pass must not read the fact out of it either.
    fn control_frame_with_call(
        fact: summrise_protocol::ControlStateV1,
        certificate: Option<summrise_protocol::SubkeyCertificate>,
    ) -> RemoteFrame {
        let mut frame = door_frame(call("state.get"), None);
        frame.control = Some(fact);
        frame.subkey = certificate;
        frame
    }

    fn admit_control_frame(frame: &RemoteFrame) -> Result<Admitted<'_>, GrantRefusal> {
        admit(
            frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Mesh,
            &NonceLog::new(),
        )
    }

    #[test]
    fn a_verified_control_fact_confirms_the_pin_and_admits_as_control() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let frame = control_frame(signed_control_fact(&signing(), 2, &workspace()), None);
        assert_eq!(
            admit_control_frame(&frame),
            Ok(Admitted::Control),
            "a verified fact is admitted as control: no call, no answer, no refusal row"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(
            pin.grant_epoch(),
            2,
            "the verified fact raised and confirmed the pin"
        );
        assert!(pin.is_confirmed());
    }

    #[test]
    fn a_control_fact_beside_a_call_confirms_nothing() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let frame = control_frame_with_call(signed_control_fact(&signing(), 2, &workspace()), None);
        assert_eq!(
            admit_control_frame(&frame).err(),
            Some(GrantRefusal::NoGrant),
            "a frame hiding a control section beside a call is read as a call, not a fact"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(
            pin.grant_epoch(),
            1,
            "the fact beside the call confirmed nothing, as the console's control rule drops it whole"
        );
        assert!(!pin.is_confirmed());
    }

    #[test]
    fn a_subkey_signed_control_fact_without_its_certificate_is_refused() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let frame = control_frame(
            signed_control_fact(&control_subkey(), 2, &workspace()),
            None,
        );
        assert_eq!(
            admit_control_frame(&frame).err(),
            Some(GrantRefusal::BadSignature),
            "no certificate is the root path, and the root did not sign this fact"
        );
        assert_eq!(
            crate::node::current_pin().expect("seeded").grant_epoch(),
            1,
            "the refused fact confirms nothing"
        );
    }

    #[test]
    fn a_control_fact_for_another_workspace_confirms_nothing() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let other = "08".repeat(16);
        assert_ne!(other, workspace());
        let frame = control_frame(signed_control_fact(&signing(), 2, &other), None);
        assert_eq!(
            admit_control_frame(&frame),
            Ok(Admitted::Control),
            "a verified fact for another workspace is not a call; it simply confirms nothing"
        );
        assert_eq!(
            crate::node::current_pin().expect("seeded").grant_epoch(),
            1,
            "a stranger's fact does not move this device's pin"
        );
    }

    #[test]
    fn a_control_fact_signed_by_a_foreign_key_is_refused_whole() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let foreign = SigningKey::from_bytes(&[0x66; 32]);
        let frame = control_frame(signed_control_fact(&foreign, 2, &workspace()), None);
        assert_eq!(
            admit_control_frame(&frame).err(),
            Some(GrantRefusal::BadSignature),
            "a forged control fact is still refused, never admitted as control"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(pin.grant_epoch(), 1);
        assert!(!pin.is_confirmed(), "the refused fact confirms nothing");
    }

    #[test]
    fn a_chained_control_fact_confirms_and_a_forged_chain_confirms_nothing() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let certificate = summrise_protocol::sign_subkey(
            &signing(),
            2,
            &control_subkey().verifying_key(),
            DOOR_NOW - 1_000,
        );
        let frame = control_frame(
            signed_control_fact(&control_subkey(), 2, &workspace()),
            Some(certificate.clone()),
        );
        assert_eq!(admit_control_frame(&frame), Ok(Admitted::Control));
        assert_eq!(crate::node::current_pin().expect("seeded").grant_epoch(), 2);

        // The same fact under a certificate the attacker signed: refused whole, and
        // the pin stays where the good fact left it.
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let attacker = SigningKey::from_bytes(&[0x65; 32]);
        let forged_cert = summrise_protocol::sign_subkey(
            &attacker,
            2,
            &control_subkey().verifying_key(),
            DOOR_NOW - 1_000,
        );
        let forged = control_frame(
            signed_control_fact(&control_subkey(), 2, &workspace()),
            Some(forged_cert),
        );
        assert_eq!(
            admit_control_frame(&forged).err(),
            Some(GrantRefusal::BadSignature),
            "a frame claiming a chain is bound by it"
        );
        assert_eq!(crate::node::current_pin().expect("seeded").grant_epoch(), 1);

        // A root-signed fact beside a true certificate: the signature is checked
        // under the chained subkey and fails — exclusive selection, no root retry.
        let mixed = control_frame(
            signed_control_fact(&signing(), 2, &workspace()),
            Some(certificate),
        );
        assert_eq!(
            admit_control_frame(&mixed).err(),
            Some(GrantRefusal::BadSignature)
        );
    }

    #[test]
    fn a_control_fact_beside_a_grant_leaves_the_grant_path_unchanged() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let grant = grant_for(&device_id(), &["state.get"], DOOR_NOW + 60_000);
        let mut frame = remote_frame(call("state.get"), Some(grant.clone()));
        frame.control = Some(signed_control_fact(&signing(), 1, &workspace()));
        assert_eq!(
            admit_control_frame(&frame),
            Ok(Admitted::Grant(&grant)),
            "the grant authority admits as it always did; the fact is not this branch's"
        );
    }

    #[test]
    fn the_control_roles_signed_frame_confirms_the_pin_through_the_control_authority() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 1));
        let root = signing();
        let certificate = summrise_protocol::sign_subkey(
            &root,
            2,
            &control_subkey().verifying_key(),
            DOOR_NOW - 1_000,
        );
        let role_subkey = summrise_protocol::subkey::Subkey {
            key: control_subkey(),
            certificate,
            min_epoch: 2,
        };
        let fact = summrise_control::mint::control_fact::sign_control_fact(
            &root.verifying_key(),
            &role_subkey,
            &workspace(),
            2,
            DOOR_NOW,
        )
        .expect("the control role signs the fact");
        let text = summrise_control::mint::control_fact::control_frame(&fact)
            .expect("the control frame serializes");
        let frame: RemoteFrame = serde_json::from_str(&text).expect("the wire frame parses");
        assert!(frame.mcp.is_none(), "a control frame carries no call");
        assert_eq!(
            admit_control_frame(&frame),
            Ok(Admitted::Control),
            "the control role's fact confirms the pin and is admitted as control"
        );
        let pin = crate::node::current_pin().expect("seeded");
        assert_eq!(pin.grant_epoch(), 2);
        assert!(pin.is_confirmed());
    }
}
