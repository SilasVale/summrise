//! Frame reading and control facts: what an unparsable or busy frame answers, and the
//! console's one control statement.
//!
//! Extracted from `console.rs`/`serve.rs` (the serve-loop split's fourth cut): the pure-ish
//! frame helpers the serve loop calls before it dispatches anything. They take no socket and
//! spawn nothing; the serve loop keeps the socket and the dispatch.

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};

use crate::entry::subkey::SubkeyTrust;
use crate::node;
use crate::remote::{self, RemoteFrame};

/// The JSON-RPC code a frame answers when no permit was free inside [`IN_FLIGHT_WAIT`].
///
/// It is not [`remote::GRANT_REFUSAL_CODE`]: the frame's grant may be perfectly good, the device
/// just could not run the call now. The console forwards this envelope to its client unchanged, so
/// the page reads [`DEVICE_BUSY_MESSAGE`] rather than a 30 s timeout.
pub(super) const DEVICE_BUSY_CODE: i32 = -32003;

/// The sentence a client reads when the channel is at [`MAX_IN_FLIGHT_FRAMES`].
pub(super) const DEVICE_BUSY_MESSAGE: &str =
    "the device is busy: too many requests are already running; retry shortly";

/// The answer a frame gets when it waited [`IN_FLIGHT_WAIT`] for a permit and the channel was full.
///
/// The shape is the one a refused frame answers with — `{"id","error":jsonrpc_error(...)}` — so the
/// console's waiter is released and the page reads a sentence instead of timing out. The frame id
/// still correlates it. A frame that does not parse cannot be correlated, so it gets no answer (the
/// handler would not have answered it either). The returned tool is what the audit line names.
pub(super) fn busy_answer(text: &str) -> Option<(Value, String)> {
    let frame: RemoteFrame = serde_json::from_str(text).ok()?;
    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(remote::requested_tool)
        .unwrap_or("(unknown)")
        .to_owned();
    let answer = json!({
        "id": frame.id,
        "error": remote::jsonrpc_error(request_id, DEVICE_BUSY_CODE, DEVICE_BUSY_MESSAGE),
    });
    Some((answer, tool))
}

/// Add this build's advertised features and the epoch pin it applied to one host report.
///
/// Both members are additive: an old console reads the frame exactly as before, and a device with
/// no pin sends no `epoch` at all rather than a zero that would read as a real epoch.
pub(super) fn status_frame(
    text: &str,
    epoch: Option<u64>,
    revocation_epoch: Option<u64>,
) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            value["features"] = json!({ "control_state": 1, "revocations": 1 });
            if let Some(epoch) = epoch {
                value["epoch"] = json!(epoch);
            }
            if let Some(revocation_epoch) = revocation_epoch {
                value["revocation_epoch"] = json!(revocation_epoch);
            }
            value.to_string()
        }
        Err(_) => text.to_owned(),
    }
}

/// The process subkey floor for control facts: the deployment flag and the persisted floor,
/// read at the door.
///
/// A malformed deployment value revokes nothing (`min_epoch_from`), exactly as at the entry
/// doors; the signed chain still gates every fact that carries a certificate. The persisted
/// floor is this process's atomic, restored at boot, so a restart's learned floor reaches the
/// control-fact door as well as the entry doors.
pub(super) fn control_subkey_floor() -> u64 {
    crate::node::process_min_epoch()
}

/// Apply a signed control-state fact, or say the frame is not a control-only one.
///
/// A control frame is not a call: it is verified against the console key this device pins, raises
/// the monotonic `(workspace, epoch)` pin, and returns without an answer, an audit row or a
/// journal row. Every failure is silent for the same reason. A frame that mixes control with a
/// call is dropped as malformed, so no caller can hide work behind a control section.
///
/// A frame carrying a `subkey` certificate beside its control fact is signed by that epoch
/// subkey: the certificate chain-checks against the pinned root at the fact's own epoch under
/// `subkey_min_epoch` (root signature first, then floor, equality, expiry - the protocol's
/// order) and only then is the fact's signature checked, with the chained key. No certificate
/// is the root path, unchanged. A present-but-broken certificate refuses the fact whole: there
/// is no fallback to the root key for a fact that arrived claiming a subkey. Everything after
/// the signature - the workspace check and [`node::confirm_pin`]'s monotonic confirm - is
/// untouched: a chained fact confirms an equal epoch and raises a higher one, and a lower one
/// still changes nothing.
pub(super) fn handle_control(
    frame: &RemoteFrame,
    key: Option<&VerifyingKey>,
    subkey_min_epoch: u64,
    revocations: &crate::revocations::RevocationPin,
) -> bool {
    let control = frame.control.as_ref();
    let signed_revocations = frame.revocations.as_ref();
    if control.is_none() && signed_revocations.is_none() {
        return false;
    }
    // Two control members, or a control member beside a call, is dropped whole: no caller may
    // hide work behind a control section, and the two control facts have different epochs.
    if frame.mcp.is_some()
        || frame.subscribe.is_some()
        || frame.events.is_some()
        || frame.unsubscribe.is_some()
        || frame.grant.is_some()
        || frame.token.is_some()
        || frame.principal.is_some()
        || frame.trace.is_some()
        || (control.is_some() && signed_revocations.is_some())
    {
        return true;
    }
    if let Some(snapshot) = signed_revocations {
        let Some(key) = key else {
            return true;
        };
        let workspace = match crate::node::current_pin() {
            Some(pin) => pin.workspace().to_owned(),
            None => return true,
        };
        // The frame's subkey member, when present, is the certificate the snapshot chains to:
        // it chain-checks against the pinned root at this process's floor (the deployment flag
        // and the persisted learned floor, whichever is higher; `from_process` reads the one
        // seam) before the snapshot's signature is believed. Absent is the root path, unchanged.
        // The certifying epoch binding is trivial (the snapshot names no grant epoch — C5b D1),
        // so the floor, the expiry and the monotonic counter carry the security.
        let min_epoch = crate::entry::subkey::SubkeyTrust::from_process(*key).min_epoch;
        let now_ms = crate::http::now_ms().max(0) as u64;
        match revocations.apply_signed(
            snapshot,
            key,
            &workspace,
            now_ms,
            crate::revocations::enabled(),
            frame.subkey.as_ref(),
            min_epoch,
        ) {
            Ok(crate::revocations::Applied::Replaced) => {}
            Ok(crate::revocations::Applied::EqualEpochIgnored) => {
                eprintln!(
                    "summrise-device: ignoring a revocation snapshot at the pinned epoch with a different set"
                );
            }
            Ok(
                crate::revocations::Applied::Unchanged
                | crate::revocations::Applied::Stale
                | crate::revocations::Applied::Disabled,
            ) => {}
            Err(error) => {
                eprintln!("summrise-device: a revocation snapshot was not applied: {error}");
            }
        }
        return true;
    }
    let Some(control) = control else {
        return true;
    };
    let Some(key) = key else {
        return true;
    };
    let now_ms = crate::http::now_ms().max(0) as u64;
    // The key this fact's signature is checked with: the pinned root when no certificate rides
    // beside the fact, else the subkey its verified chain names. A broken chain drops the fact.
    let trust = SubkeyTrust {
        root_key: *key,
        min_epoch: subkey_min_epoch,
    };
    let key = match trust.document_key(frame.subkey.as_ref(), control.grant_epoch, now_ms) {
        Ok(key) => key,
        Err(_) => return true,
    };
    let bytes = control.signature.as_bytes();
    if bytes.len() != 128 {
        return true;
    }
    let mut raw = [0u8; 64];
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let text = std::str::from_utf8(pair)
            .ok()
            .and_then(|text| u8::from_str_radix(text, 16).ok());
        let Some(byte) = text else {
            return true;
        };
        raw[index] = byte;
    }
    if key
        .verify_strict(
            control.canonical_message().as_bytes(),
            &Signature::from_bytes(&raw),
        )
        .is_err()
    {
        return true;
    }
    if node::current_pin().is_some_and(|pin| pin.workspace() != control.workspace) {
        return true;
    }
    // A control fact is the console's statement of its current epoch, so it confirms the pin
    // even at an equal epoch; a higher one raises and confirms together.
    node::confirm_pin(&control.workspace, control.grant_epoch, now_ms);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_control_fact_floor_reads_the_process_floor() {
        let _guard = crate::node::process_floor_for_test(9);
        assert_eq!(
            control_subkey_floor(),
            9,
            "the control-fact door reads the process floor, including the persisted one"
        );
    }
}
