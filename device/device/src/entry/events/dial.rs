//! The hub entry's remote follow leg: the one mesh stream open per online node, its credential
//! and its handshake.
//!
//! The entry is a forwarder here too: it builds the portable principal credential from the
//! browser's own assertion (attribute `/events` cursor binding, target `mcp:<device>`, fresh
//! holder proof), dials the target's internal `events.follow` stream, and reads the node wire
//! from the opened stream. The target's one admission pass and its `journal.read` audit pair are
//! the decision; this module only carries the follow and distinguishes a pre-open refusal (a
//! `Kind::Res` frame: permanent for the feed) from a transport failure (retryable while the
//! fleet lists the device online).

use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::{json, Value};

use summrise_mesh::{ChannelRecvHalf, ChannelSendHalf};
use summrise_protocol::principal::{HolderProof, ProofEnvelope, PROOF_VERSION};
use summrise_protocol::{
    AssertionEnvelope, EntryCall, EntryStreamFrame, PrincipalCredential, StreamKind,
    SubkeyCertificate, ENTRY_OP_STREAM_REQUEST,
};

use super::fleet::{EventStream, FollowItem, FollowOpenError};
use super::wire::{self, NodeMessage};
use crate::entry::auth::{hex, random_hex};
use crate::entry::subkey::SubkeyTrust;
use crate::entry::upstream::{MeshSeqDecision, MeshSeqGuard};
use crate::mesh::DialedStream;

/// One closed `events.follow` open body, validated.
pub(crate) fn follow_call(
    caller: &str,
    assertion: &str,
    from_seq: u64,
    request_id: &str,
) -> Option<EntryCall> {
    let call = EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": wire::EVENT_FOLLOW_ROUTE,
            "path": wire::EVENT_FOLLOW_PATH,
            "query": Value::Null,
            "headers": {},
            "body_b64": Value::Null,
            "assertion": assertion,
            "entry_device": caller,
            "request_id": request_id,
            "cursor": from_seq,
        }),
    );
    call.validate().ok()?;
    Some(call)
}

/// What one remote attempt's credential needs besides the assertion itself.
pub(crate) struct CredentialFacts<'a> {
    /// This entry's per-process holder key: the assertion names its public half.
    pub(crate) holder: &'a SigningKey,
    /// The entry's pinned root: used only to tell a root-signed assertion from a subkey-signed
    /// one, so the target gets the right `subkey` member.
    pub(crate) root_key: Option<VerifyingKey>,
    /// The pinned epoch subkey certificate, when this entry believes one.
    pub(crate) subkey_certificate: Option<SubkeyCertificate>,
}

/// Build the portable principal credential for one target follow.
///
/// The browser's assertion names this entry's holder key; the proof here is fresh, bound to
/// `mcp:<device>` and to the `GET /events {"cursor": from_seq}` request the target will verify.
/// `None` when the assertion cannot be parsed or the binding cannot be built — a pre-open
/// refusal, never a malformed frame.
pub(crate) fn target_credential(
    facts: &CredentialFacts<'_>,
    assertion_text: &str,
    device: &str,
    from_seq: u64,
    now_ms: u64,
) -> Option<(PrincipalCredential, Option<SubkeyCertificate>)> {
    let envelope: AssertionEnvelope = serde_json::from_str::<Value>(assertion_text)
        .ok()
        .and_then(|value| AssertionEnvelope::from_value(&value).ok())?;
    let binding_body = json!({ "cursor": from_seq });
    let binding = crate::principal::RequestBinding::PageApi {
        method: "GET",
        path: wire::EVENT_FOLLOW_PATH,
        body: Some(&binding_body),
    };
    let proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: crate::principal::assertion_hash(&envelope.assertion, &envelope.signature),
        nonce: random_hex(16),
        issued_at_ms: now_ms,
        target: format!("mcp:{device}"),
        request_hash: binding.hash(),
    };
    let signature = facts.holder.sign(proof.canonical_message().as_bytes());
    let proof = ProofEnvelope {
        proof,
        signature: hex(&signature.to_bytes()),
    };
    // Which key signed the assertion decides which `subkey` member the frame carries: a
    // root-signed assertion must not carry a certificate (the target would verify it against
    // the subkey and refuse), and a subkey-signed one needs its certificate to chain.
    let root_signed = facts.root_key.is_some_and(|root| {
        summrise_mesh::keys::hex_decode(&envelope.signature)
            .ok()
            .and_then(|bytes| Signature::from_slice(&bytes).ok())
            .is_some_and(|signature| {
                root.verify_strict(envelope.canonical_message().as_bytes(), &signature)
                    .is_ok()
            })
    });
    let certificate = if root_signed {
        None
    } else {
        facts.subkey_certificate.clone()
    };
    Some((
        PrincipalCredential {
            assertion: envelope,
            proof,
        },
        certificate,
    ))
}

/// The route's verifying key under the entry's subkey trust (a route is subkey-signed in
/// production and may be root-signed in a root-path fixture).
pub(crate) fn route_key(
    subkey: &SubkeyTrust,
    route: &summrise_protocol::route::RouteGrantEnvelope,
    certificate: Option<&SubkeyCertificate>,
    now_ms: u64,
) -> Option<VerifyingKey> {
    subkey
        .assertion_key(certificate, route.route_grant.grant_epoch, now_ms)
        .ok()
}

/// What one read from the target stream delivered while the follow is open.
enum Step {
    /// One decoded node-wire message.
    Message(NodeMessage),
    /// A terminal `error` frame (a pre-open refusal, like `Res`).
    Error,
    /// A `Kind::Res` refusal before any chunk.
    Refused,
    /// A clean `end` frame.
    End,
    /// The channel closed without a terminal frame.
    Closed,
    /// A protocol violation, transport failure or read timeout.
    Failed,
}

/// One opened node follow: reads the raw stream frames, enforces the frame seq discipline and
/// decodes the node wire.
///
/// The send half is kept alive for the follow's life: dropping it would half-close the channel
/// and end the target's producer.
pub(crate) struct RemoteFollow {
    device: String,
    _send: ChannelSendHalf,
    recv: ChannelRecvHalf,
    guard: MeshSeqGuard,
}

impl RemoteFollow {
    /// Complete the open handshake on a freshly dialed stream: the first message must be
    /// `hello` naming `device`, within [`wire::NODE_OPEN_TIMEOUT`].
    ///
    /// A `Kind::Res` refusal (or a terminal error frame) before `hello` is [`FollowOpenError::Refused`]
    /// — permanent for this feed, no hot retry and no repeated target audit pairs. A timeout,
    /// closed channel or malformed handshake is [`FollowOpenError::Unavailable`].
    pub(crate) async fn open(
        dialed: DialedStream,
        device: &str,
    ) -> Result<RemoteFollow, FollowOpenError> {
        let mut follow = RemoteFollow {
            device: device.to_owned(),
            _send: dialed.send,
            recv: dialed.recv,
            guard: MeshSeqGuard::new(),
        };
        match tokio::time::timeout(wire::NODE_OPEN_TIMEOUT, follow.read_step()).await {
            Err(_) => Err(FollowOpenError::Unavailable),
            Ok(Step::Message(NodeMessage::Hello { device: got, .. })) if got == follow.device => {
                Ok(follow)
            }
            Ok(Step::Refused) | Ok(Step::Error) => Err(FollowOpenError::Refused),
            Ok(_) => Err(FollowOpenError::Unavailable),
        }
    }

    /// Read one stream step, skipping frames that are not this stream's (the channel also
    /// carries unary answers in principle).
    async fn read_step(&mut self) -> Step {
        loop {
            let frame = match self.recv.recv_frame().await {
                Ok(frame) => frame,
                Err(_) => return Step::Closed,
            };
            match frame.kind {
                summrise_mesh::Kind::Res => return Step::Refused,
                summrise_mesh::Kind::Stream => {
                    let Some(parsed) = frame
                        .payload
                        .get("entry_stream")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<EntryStreamFrame>(value).ok())
                    else {
                        return Step::Failed;
                    };
                    match self.guard.decide(&parsed) {
                        MeshSeqDecision::Drop => continue,
                        MeshSeqDecision::Fail => return Step::Failed,
                        MeshSeqDecision::Deliver => match parsed.kind {
                            StreamKind::End => return Step::End,
                            StreamKind::Error => return Step::Error,
                            StreamKind::Chunk => {
                                let Some(bytes) = parsed
                                    .body_b64
                                    .as_deref()
                                    .and_then(|text| crate::mcp::BASE64.decode(text).ok())
                                else {
                                    return Step::Failed;
                                };
                                return match wire::parse_node_message(&bytes) {
                                    Ok(message) => Step::Message(message),
                                    Err(()) => Step::Failed,
                                };
                            }
                        },
                    }
                }
                // The channel also carries unary traffic in principle; this frame is not the
                // stream's.
                _ => continue,
            }
        }
    }
}

#[axum::async_trait]
impl EventStream for RemoteFollow {
    async fn next(&mut self) -> FollowItem {
        // Three missed node heartbeats (45 s production) close a silent follow as a failure.
        let step = match tokio::time::timeout(wire::NODE_READ_TIMEOUT, self.read_step()).await {
            Err(_) => Step::Failed,
            Ok(step) => step,
        };
        match step {
            Step::Message(NodeMessage::Reset(reset)) => FollowItem::Reset(reset),
            Step::Message(NodeMessage::Row(envelope)) => FollowItem::Row(envelope),
            Step::Message(NodeMessage::Heartbeat) => FollowItem::Heartbeat,
            // `hello` is the open handshake and appears once; a second one is a protocol
            // violation, never a second device identity.
            Step::Message(NodeMessage::Hello { .. }) => FollowItem::Fail,
            Step::End => FollowItem::End,
            Step::Error | Step::Refused | Step::Closed | Step::Failed => FollowItem::Fail,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_call_carries_the_cursor_in_the_binding_body() {
        let call = follow_call(
            &"ab".repeat(32),
            "{\"assertion\":{},\"signature\":\"00\"}",
            7,
            "0123456789abcdef0123456789abcdef",
        )
        .expect("a valid call");
        assert_eq!(call.body["route"], "events.follow");
        assert_eq!(call.body["path"], "/events");
        assert_eq!(call.body["method"], "GET");
        assert_eq!(call.body["cursor"], 7);
        assert_eq!(call.body["entry_device"], "ab".repeat(32));
        // A malformed cursor never becomes a call.
        assert!(follow_call("not-hex", "a", 0, "0123456789abcdef0123456789abcdef").is_none());
    }
}
