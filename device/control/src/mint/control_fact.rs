//! Signed control-state facts: the epoch fact and the revocation snapshot that a hub control
//! role publishes after a bump or a peer revocation (M3b §5.7). The control role holds only the
//! epoch subkey, so every fact is signed by it after the one protocol chain check; a broken
//! subkey produces no fact (never a root-signed fallback).

use ed25519_dalek::{Signer, VerifyingKey};
use summrise_protocol::{ControlStateV1, Frame as ProtocolFrame};

use crate::assertion::Subkey;
use crate::hex;

/// One signed epoch fact, ready for the frame.
pub struct SignedControlFact {
    /// The signed `control` frame member.
    pub control: ControlStateV1,
    /// The subkey certificate carried as the frame's sibling `subkey` member.
    pub subkey: summrise_protocol::SubkeyCertificate,
}

/// Sign one control-state fact at `epoch` for `workspace` when `now_ms` is the issue instant.
///
/// A malformed fact (bad workspace width or non-zero placeholder signature) or a subkey chain
/// that does not verify at this epoch under the floor is `None`: the caller publishes nothing
/// rather than an unsigned or root-signed fact.
pub fn sign_control_fact(
    root: &VerifyingKey,
    subkey: &Subkey,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Option<SignedControlFact> {
    let mut control = ControlStateV1::new(workspace, epoch, now_ms, &"00".repeat(64)).ok()?;
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        control.grant_epoch,
        now_ms,
    )
    .ok()?;
    control.signature = hex::encode(
        &signing
            .sign(control.canonical_message().as_bytes())
            .to_bytes(),
    );
    Some(SignedControlFact {
        control,
        subkey: certificate,
    })
}

/// Wrap one signed epoch fact in the control-only frame the mesh carries.
pub fn control_frame(fact: &SignedControlFact) -> Option<String> {
    serde_json::to_string(&ProtocolFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: Some(fact.control.clone()),
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
        subkey: Some(fact.subkey.clone()),
    })
    .ok()
}
