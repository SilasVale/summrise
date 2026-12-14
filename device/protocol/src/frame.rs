//! One frame on the console-device channel: the envelope members a call, a subscription or a
//! control frame may carry, and the constructors that clear the rest.
//!
//! Extracted from `lib.rs`; the member types stay in the crate root and are re-exported there, so
//! `Frame`'s public field types are unchanged.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    ControlStateV1, EntryCall, EntryStreamFrame, EntryStreamUp, EventsSubscribe, GrantEnvelope,
    PeerRevocationsV1, PrincipalCredential, SubkeyCertificate, Subscribe, TokenScope, Unsubscribe,
};

/// The frame a remote transport carries from a console to a device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    /// The sender's correlation id, echoed in the answer.
    pub id: u64,
    /// The JSON-RPC request itself, forwarded to the MCP handler unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
    /// "Keep sending this session's output until I say stop."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<Subscribe>,
    /// "Also push this device's own events from this sequence."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<EventsSubscribe>,
    /// "Stop the subscription with this id."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsubscribe: Option<Unsubscribe>,
    /// The grant the sender says authorizes the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant: Option<GrantEnvelope>,
    /// The console's permanent-token scope, when the frame carries one instead of a grant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenScope>,
    /// The portable principal credential, when the caller carries one instead of a grant or token.
    ///
    /// Additive: an old device ignores the member, and this build ignores it when verification is
    /// off. At most one of `principal`, `grant` and `token` may be present on one frame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub principal: Option<PrincipalCredential>,
    /// The `trace.call` the console minted for this exchange.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace: Option<String>,
    /// A signed current-epoch fact. A control-only frame carries no call and writes no answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<ControlStateV1>,
    /// One call the entry door makes to the control plane over this same channel.
    ///
    /// Additive and optional: an old console ignores the member (and an old device never sends
    /// one), and the entry door is off by default. The answer comes back as
    /// `{"id": <same id>, "entry_reply": {...}}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<EntryCall>,
    /// A signed peer-revocation snapshot. A control-only frame carries no call and writes no
    /// answer; a frame with two control members is dropped whole by the device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revocations: Option<PeerRevocationsV1>,
    /// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
    ///
    /// Additive and optional like `entry`: an old peer ignores the member. The frames of one
    /// stream share the call's frame id, and the stream's end is an `end`/`error` member, never
    /// this member's absence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_stream: Option<EntryStreamFrame>,
    /// One upstream frame of a stream the entry door opened, on the same frame id as the
    /// downstream [`Frame::entry_stream`] frames.
    ///
    /// Additive and optional like `entry`; the closed meaning of `body` is the receiver's
    /// pass, not this frame's shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_stream_up: Option<EntryStreamUp>,
    /// The root-signed epoch-subkey certificate the signed member on this frame chains to,
    /// when a subkey signed it (C5b M1, Step 0 carriage).
    ///
    /// Additive and optional like `entry`: an old peer ignores the member, and an absent member
    /// is the root path byte-for-byte. The certificate is believed only after
    /// [`SubkeyCertificate::verify_chain`] against the receiver's pinned root; each duty names
    /// the signed epoch it binds (the peer-revocation snapshot binds the certificate's own
    /// epoch — it carries no grant epoch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subkey: Option<SubkeyCertificate>,
}

impl Frame {
    /// A plain call's frame.
    pub fn call(id: u64, mcp: Value) -> Self {
        Self {
            id,
            mcp: Some(mcp),
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    /// A subscription to this device's own events, from `from_seq` (0 replays what is retained).
    pub fn events(id: u64, from_seq: u64) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: Some(EventsSubscribe { from_seq }),
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    /// A subscription to a terminal session, and the `terminal.read` that authorizes it.
    pub fn follow(id: u64, terminal_read: Value, session_id: String, from: u64) -> Self {
        Self {
            id,
            mcp: Some(terminal_read),
            subscribe: Some(Subscribe { session_id, from }),
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    /// The end of the subscription whose frame id was `sub`.
    pub fn unsubscribe(id: u64, sub: u64) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: Some(Unsubscribe { sub }),
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    /// One call the entry door makes to the control plane over this channel.
    pub fn entry(id: u64, call: EntryCall) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: Some(call),
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
            subkey: None,
        }
    }

    /// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
    pub fn entry_stream(id: u64, frame: EntryStreamFrame) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: Some(frame),
            entry_stream_up: None,
            subkey: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::tests::stream_chunk;
    use crate::ENTRY_OP_EXCHANGE;

    #[test]
    fn an_entry_call_is_an_optional_additive_frame_member() {
        let plain = Frame::call(
            7,
            json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        );
        let text = serde_json::to_value(&plain).expect("the frame serializes");
        assert!(
            text.get("entry").is_none(),
            "a frame without an entry call writes no member"
        );

        let mut calling = plain.clone();
        calling.entry = Some(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            json!({"token": "00".repeat(32)}),
        ));
        let text = serde_json::to_value(&calling).expect("the frame serializes");
        assert_eq!(text["entry"]["v"], 1);
        assert_eq!(text["entry"]["op"], "auth.exchange");
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry, calling.entry);
    }

    #[test]
    fn frame_entry_stream_is_additive_and_its_constructor_clears_the_rest() {
        let plain = Frame::call(
            7,
            json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        );
        let text = serde_json::to_value(&plain).expect("the frame serializes");
        assert!(text.get("entry_stream").is_none());
        assert!(text.get("entry_stream_up").is_none());
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry_stream, None);
        assert_eq!(read.entry_stream_up, None);

        let chunk = stream_chunk(0, "aGk=");
        let frame = Frame::entry_stream(9, chunk.clone());
        assert_eq!(frame.entry_stream, Some(chunk));
        assert_eq!(frame.id, 9);
        assert!(frame.mcp.is_none());
        assert!(frame.subscribe.is_none());
        assert!(frame.events.is_none());
        assert!(frame.unsubscribe.is_none());
        assert!(frame.grant.is_none());
        assert!(frame.token.is_none());
        assert!(frame.principal.is_none());
        assert!(frame.trace.is_none());
        assert!(frame.control.is_none());
        assert!(frame.entry.is_none());
        assert!(frame.revocations.is_none());
        assert!(frame.entry_stream_up.is_none());

        let text = serde_json::to_value(&frame).expect("the frame serializes");
        assert_eq!(text["entry_stream"]["kind"], "chunk");
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry_stream, frame.entry_stream);
    }

    #[test]
    fn frame_subkey_is_additive_and_absent_is_the_root_path() {
        let plain = Frame::call(
            7,
            json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        );
        let text = serde_json::to_value(&plain).expect("the frame serializes");
        assert!(
            text.get("subkey").is_none(),
            "a root-signed frame writes no subkey member"
        );
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.subkey, None);

        let root = ed25519_dalek::SigningKey::from_bytes(&[0x51; 32]);
        let subkey = ed25519_dalek::SigningKey::from_bytes(&[0x52; 32]);
        let certificate = crate::sign_subkey(&root, 3, &subkey.verifying_key(), 1_700_000_000_000);
        let mut signed = plain.clone();
        signed.subkey = Some(certificate.clone());
        let text = serde_json::to_value(&signed).expect("the frame serializes");
        assert_eq!(text["subkey"]["epoch"], 3);
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.subkey, Some(certificate));
    }
}
