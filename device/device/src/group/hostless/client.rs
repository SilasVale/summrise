//! Peer client for hostless membership/sync RPC over the existing pinned mesh session.
//!
//! Every call is one `{"hostless":{op,params,id}}` request frame on the serving session's
//! [`crate::mesh::DialSlot`] (never a second mesh session under this device's identity), bounded by
//! an explicit budget, and refused before dialing when the request could not fit one 1 MiB mesh
//! frame. The transport is a trait so the node logic is tested in-process against fake peers with
//! the same envelope/dispatch code the mesh arm uses.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use summrise_mesh::frame::MAX_FRAME_BYTES;
use summrise_mesh::{Frame, Kind};

use super::protocol::{now_ms, parse_answer, request_envelope, HOSTLESS_KEY};
use super::HostlessError;

/// A boxed transport future; the trait stays object-safe for `Arc<dyn Transport>`.
pub type HostlessFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, HostlessError>> + Send + 'a>>;

/// How one node reaches a peer. Production uses [`MeshTransport`]; tests use an in-process fake.
pub trait Transport: Send + Sync {
    /// Send one hostless op to `peer` and return its `result` (or the peer's closed error).
    fn call<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> HostlessFuture<'a>;
}

static NEXT_FRAME_ID: AtomicU64 = AtomicU64::new(1);

fn next_frame_id() -> u64 {
    NEXT_FRAME_ID.fetch_add(1, Ordering::Relaxed)
}

/// The serialized mesh frame size of one hostless request (conservative: uses `u64::MAX` id).
pub fn request_frame_bytes(op: &str, params: &Value) -> usize {
    let frame = Frame {
        kind: Kind::Req,
        id: u64::MAX,
        payload: request_envelope(op, params.clone(), u64::MAX),
    };
    serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

/// Whether a raw payload can ride one mesh frame.
pub fn payload_fits_frame(payload: &Value) -> bool {
    serde_json::to_vec(payload)
        .map(|encoded| encoded.len() <= MAX_FRAME_BYTES)
        .unwrap_or(false)
}

/// Send one already-built hostless payload to `peer` on the serving mesh session and return the
/// peer's `result`. Shared by the membership transport and (slice 3) direct MCP frames.
pub async fn dial_payload(
    dial: &crate::mesh::DialSlot,
    peer: &str,
    payload: Value,
    budget: Duration,
) -> Result<Value, HostlessError> {
    if !payload_fits_frame(&payload) {
        return Err(HostlessError::new(
            "payload_too_large",
            "the request is larger than the 1 MiB mesh frame limit",
        ));
    }
    let (_, handle) = dial.snapshot();
    let Some(handle) = handle else {
        return Err(HostlessError::new(
            "no_mesh",
            "this device has no mesh session to dial a peer on",
        ));
    };
    let peer = peer.to_owned();
    let work = async move {
        let now = now_ms();
        let mut channel = handle
            .connect_as_client(&peer, now)
            .await
            .map_err(|error| HostlessError::new("unreachable", short_reason(error)))?;
        let frame = Frame {
            kind: Kind::Req,
            id: next_frame_id(),
            payload,
        };
        channel
            .send_frame(&frame)
            .await
            .map_err(|error| HostlessError::new("unreachable", short_reason(error)))?;
        let answer = channel
            .recv_frame()
            .await
            .map_err(|error| HostlessError::new("unreachable", short_reason(error)))?;
        if answer.kind != Kind::Res {
            return Err(HostlessError::new(
                "protocol_error",
                "the peer answered with a frame that is not a response",
            ));
        }
        parse_answer(&answer.payload)
    };
    match tokio::time::timeout(budget, work).await {
        Ok(result) => result,
        Err(_) => Err(HostlessError::new(
            "timeout",
            "the peer did not answer within the bounded wait",
        )),
    }
}

/// The production transport: one hostless op per dial on the serving session's dial slot.
#[derive(Clone)]
pub struct MeshTransport {
    dial: crate::mesh::DialSlot,
}

impl MeshTransport {
    /// Wrap the process's serving-session dial slot.
    pub fn new(dial: crate::mesh::DialSlot) -> Self {
        Self { dial }
    }

    /// The shared dial slot (for slice 3's direct-MCP caller, which uses the same session).
    pub fn dial_slot(&self) -> &crate::mesh::DialSlot {
        &self.dial
    }
}

impl Transport for MeshTransport {
    fn call<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> HostlessFuture<'a> {
        let peer = peer.to_owned();
        let op = op.to_owned();
        let dial = self.dial.clone();
        Box::pin(async move {
            let id = next_frame_id();
            let payload = request_envelope(&op, params, id);
            dial_payload(&dial, &peer, payload, Duration::from_millis(budget_ms.max(100))).await
        })
    }
}

/// Build the response payload for one hostless result (used by the mesh dispatch arm and tests).
pub fn result_payload(result: Value) -> Value {
    json!({ HOSTLESS_KEY: { "ok": true, "result": result } })
}

fn short_reason(reason: impl std::fmt::Display) -> String {
    let text = reason.to_string();
    let mut short: String = text.chars().take(160).collect();
    if text.chars().count() > 160 {
        short.push('…');
    }
    short
}
