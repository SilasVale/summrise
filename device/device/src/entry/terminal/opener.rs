//! S2: the production terminal-stream opener — device resolution, one-tool child grant + one-shot
//! route, grant-framed mesh stream dial (or in-process self target), one entry ingress row, and the
//! closed refusal mapping.
//!
//! # One stream, one trace, one row, one target pair
//!
//! Every attempt that reaches an upstream open mints **one** 32-hex trace. That trace is written
//! to the entry's single `entry_route` row (`terminal.stream`, target peer, status/bytes/open
//! latency), carried as the `trace` member of the stream-open frame, and used as the target audit
//! pair's `call` join key (the allow pair for an admitted stream, the deny pair for a pre-open
//! refusal). The entry writes no allow/deny authorization row; the target writes no per-chunk
//! row. The entry row is written **once at open** (never per chunk): `200 / bytes 0 / open
//! latency` on success, `504/503/502` on a started dial failure, `502` on a self admission
//! refusal; pre-dial refusals write no row at all.
//!
//! # Closed refusals (no new literals)
//!
//! - malformed call / path / method / route / path-device mismatch → `Malformed` (502
//!   `entry_upstream_malformed`), before any trace, mint, dial or row;
//! - unknown/foreign/malformed device, row/peer mismatch, revoked, unavailable prepare, missing
//!   dialer or self executor, and any pre-dial dial refusal → `Unavailable` (uniform 503
//!   `entry_upstream_unavailable`), zero row, zero grant/route mint, zero dial;
//! - dial timeout → `Timeout` (504), one row; dial transport/session failure → `Unavailable`
//!   (503), one row; bad answer frame → `Refused("bad_answer")` (502), one row;
//! - self target admission refusal → `Refused(message)` (502), one row + the target's one deny
//!   pair carrying the trace; a remote target pre-open refusal is the no-ack stream's inherent
//!   asymmetry: the entry has already answered SSE 200 and written its 200 row, the target writes
//!   one deny pair with the trace, and the source fails (`fault` on the SSE).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use ed25519_dalek::VerifyingKey;
use serde_json::Value;
use summrise_control::serve::ControlState;
use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

use super::control::{
    ControlStreams, PrepareStreamRefusal, PreparedStream, StreamControl, STREAM_ROUTE, STREAM_TOOL,
};
use crate::entry::audit::record_route;
use crate::entry::mcp::control::DeviceRef;
use crate::entry::mcp::forward::{check_issued_route_against, mint_trace};
use crate::entry::subkey::SubkeyTrust;
use crate::entry::upstream::{
    MeshStreamSource, TerminalStreamOpener, UpstreamError, UpstreamFuture,
};
use crate::entry::HubAuthFacts;
use crate::mcp::Audit;
use crate::mesh::{DialError, MeshLink};

/// The production dial seam: one mesh dialer over the hub's link. A unit test implements this
/// with a fake that records the open facts and returns a canned source or closed failure.
#[axum::async_trait]
pub(crate) trait StreamDialer: Send + Sync {
    /// Open one terminal stream on the target under the prepared child grant and route.
    #[allow(clippy::too_many_arguments)] // one argument per frame fact, as the dial seam
    async fn dial_stream(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedStream,
        entry: EntryCall,
        trace: &str,
        now_ms: u64,
    ) -> Result<MeshStreamSource, StreamDialError>;
}

/// Why one dial did not produce a source, at the point it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamDialError {
    /// Route/grant facts failed local verification before any dial: closed 503, zero row.
    PreDial,
    /// The dial refused before sending (disabled, revoked, reused route): closed 503, zero row.
    Unavailable,
    /// An attempt started and the peer did not answer in time: closed 504, one row.
    Timeout,
    /// An attempt started and the channel/session failed: closed 503, one row.
    Transport,
    /// An attempt started and the answer frame was not one this build reads: closed 502, one row.
    BadAnswer,
}

/// The production [`StreamDialer`]: one mesh dialer over the hub's link, with the route key
/// derived from the entry's pinned trust (root or epoch subkey), mirroring
/// [`crate::entry::reads::forward::ProductionReadForwarder`].
pub(crate) struct ProductionStreamDialer {
    dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    trust: SubkeyTrust,
}

impl ProductionStreamDialer {
    /// Build one dialer over `link`; the revocation pin is the process's shared pin for `data`.
    pub(crate) fn new(link: MeshLink, trust: SubkeyTrust, data: &Path) -> Self {
        ProductionStreamDialer {
            dialer: tokio::sync::Mutex::new(crate::mesh::Dialer::new(
                link,
                crate::revocations::shared(data),
            )),
            trust,
        }
    }
}

/// Map one dial error onto the stream's closed outcomes: pre-dial refusals never write a row; a
/// timeout/transport/bad-answer attempt does. The mapping is the read path's, with
/// `PreDial` kept distinct so the opener can also refuse it without a row.
fn map_dial_error(error: DialError) -> StreamDialError {
    match error {
        DialError::Disabled
        | DialError::Route(_)
        | DialError::BadSignature
        | DialError::CallerMismatch
        | DialError::Expired
        | DialError::SamePeer
        | DialError::Reused
        | DialError::RevokedPeer => StreamDialError::Unavailable,
        DialError::Timeout => StreamDialError::Timeout,
        DialError::Session(_) | DialError::TargetMismatch => StreamDialError::Transport,
        DialError::UnexpectedAnswer => StreamDialError::BadAnswer,
    }
}

#[axum::async_trait]
impl StreamDialer for ProductionStreamDialer {
    async fn dial_stream(
        &self,
        own_peer: &str,
        target: &DeviceRef,
        prepared: &PreparedStream,
        entry: EntryCall,
        trace: &str,
        now_ms: u64,
    ) -> Result<MeshStreamSource, StreamDialError> {
        let Some(route) = prepared.route.as_ref() else {
            return Err(StreamDialError::PreDial);
        };
        check_issued_route_against(&self.trust, own_peer, target, route, now_ms)
            .map_err(|_| StreamDialError::PreDial)?;
        let key = self
            .trust
            .document_key(
                route.subkey.as_ref(),
                route.envelope.route_grant.grant_epoch,
                now_ms,
            )
            .map_err(|_| StreamDialError::PreDial)?;
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_stream_grant_for_entry(
                &route.envelope,
                &key,
                route.subkey.as_ref(),
                &prepared.grant,
                prepared.grant_subkey.as_ref(),
                entry,
                trace,
                STREAM_TOOL,
            )
            .await
            .map_err(map_dial_error)?;
        Ok(MeshStreamSource::from_dialed(
            STREAM_ROUTE.to_owned(),
            dialed,
        ))
    }
}

/// The hub's own device served in-process through the same target admission and producer: no
/// route, no dial, one target allow/deny pair under `Arrival::Mesh` with peer = own peer.
pub(crate) struct SelfTerminalStream {
    server: Arc<crate::mcp::DeviceServer>,
    key: Option<VerifyingKey>,
    own_peer: String,
}

impl SelfTerminalStream {
    /// Build the in-process self target over the hub's own `DeviceServer` and pinned root key.
    pub(crate) fn new(
        server: Arc<crate::mcp::DeviceServer>,
        key: Option<VerifyingKey>,
        own_peer: String,
    ) -> Self {
        SelfTerminalStream {
            server,
            key,
            own_peer,
        }
    }

    async fn open(
        &self,
        call: EntryCall,
        prepared: &PreparedStream,
        trace: &str,
    ) -> Result<MeshStreamSource, LocalStreamOutcome> {
        crate::mesh::stream::open_local_terminal_stream(
            Arc::clone(&self.server),
            self.key,
            &self.own_peer,
            &self.own_peer,
            call,
            &prepared.grant,
            prepared.grant_subkey.as_ref(),
            trace,
        )
        .await
        .map_err(|refusal| LocalStreamOutcome {
            message: refusal.message,
        })
    }
}

/// The target's pre-open refusal message for a self target.
pub(crate) struct LocalStreamOutcome {
    message: String,
}

/// The production [`TerminalStreamOpener`]: control resolution/prepare, the mesh dialer (when the
/// hub has a link and pinned trust) and the in-process self target (when the hub has its own
/// `DeviceServer`). A missing dialer or self executor refuses closed, never falls back.
pub(crate) struct ProductionTerminalStreams {
    control: Arc<dyn StreamControl>,
    dialer: Option<Arc<dyn StreamDialer>>,
    self_stream: Option<Arc<SelfTerminalStream>>,
    audit: Arc<Audit>,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl ProductionTerminalStreams {
    /// Build the production opener from the hub boot facts (the exact wiring `serve_entry` does).
    pub(crate) fn production(
        control: ControlState,
        facts: &HubAuthFacts,
        mesh: Option<MeshLink>,
        server: Option<Arc<crate::mcp::DeviceServer>>,
        data: &Path,
    ) -> Self {
        let control: Arc<dyn StreamControl> = Arc::new(ControlStreams::new(control));
        let own_peer = control.own_peer().to_owned();
        let dialer: Option<Arc<dyn StreamDialer>> = match (mesh, facts.root_key) {
            (Some(link), Some(root_key)) => {
                let trust = SubkeyTrust {
                    root_key,
                    min_epoch: facts.subkey_min_epoch,
                };
                Some(Arc::new(ProductionStreamDialer::new(link, trust, data)))
            }
            _ => None,
        };
        let self_stream = server
            .map(|server| Arc::new(SelfTerminalStream::new(server, facts.root_key, own_peer)));
        ProductionTerminalStreams::from_parts(
            control,
            dialer,
            self_stream,
            Arc::new(Audit::new(data)),
            Arc::new(|| crate::http::now_ms().max(0) as u64),
        )
    }

    /// Build the opener from explicit parts: the seam unit tests inject fakes and a temp audit.
    pub(crate) fn from_parts(
        control: Arc<dyn StreamControl>,
        dialer: Option<Arc<dyn StreamDialer>>,
        self_stream: Option<Arc<SelfTerminalStream>>,
        audit: Arc<Audit>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        ProductionTerminalStreams {
            control,
            dialer,
            self_stream,
            audit,
            clock,
        }
    }

    /// Write the one `entry_route` row for an attempt that reached an upstream open/decision.
    async fn record(&self, target: &DeviceRef, trace: &str, status: u16, latency_ms: u64) {
        record_route(
            &self.audit,
            trace,
            &target.peer_id,
            STREAM_ROUTE,
            status,
            0,
            latency_ms,
        )
        .await;
    }

    /// Open one terminal stream: validate, resolve, prepare, then self in-process or remote dial.
    async fn open(
        &self,
        call: EntryCall,
        expected_device: &str,
    ) -> Result<MeshStreamSource, UpstreamError> {
        // 1. Parse/validate the call shape before any trace, mint, dial or row.
        if call.op != ENTRY_OP_STREAM_REQUEST || call.validate().is_err() {
            return Err(UpstreamError::Malformed);
        }
        let Some(session) = validated_path(&call, expected_device) else {
            return Err(UpstreamError::Malformed);
        };

        // 2. One trace and one open clock for this stream attempt.
        let trace = mint_trace();
        let started = Instant::now();
        let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        // 3. Canonicalize and resolve by ownership only; no row/mint/dial on failure.
        let Some(wire) = summrise_control::serve::wire::audit_device_id(expected_device) else {
            return Err(UpstreamError::Unavailable);
        };
        let Some(target) = self.control.resolve_device(&wire) else {
            return Err(UpstreamError::Unavailable);
        };
        if target.wire_id != wire {
            return Err(UpstreamError::Unavailable);
        }
        let now_ms = (self.clock)();

        // 4. A missing executor is a pre-dial refusal: never mint a grant or route for an answer
        // that is already known to be 503 (taskbook §2.2 no-mint on pre-dial refusals).
        let is_self = target.peer_id == self.control.own_peer();
        if is_self && self.self_stream.is_none() {
            return Err(UpstreamError::Unavailable);
        }
        if !is_self && self.dialer.is_none() {
            return Err(UpstreamError::Unavailable);
        }

        // 5. Prepare the one-tool child grant (and the one-shot route for a remote target).
        let prepared = match self.control.prepare_stream(&target, now_ms).await {
            Ok(prepared) => prepared,
            Err(PrepareStreamRefusal::Unavailable | PrepareStreamRefusal::BadFacts) => {
                return Err(UpstreamError::Unavailable)
            }
        };
        let call = canonical_call(call, &wire, &session);

        // 6. The hub's own device: in-process target admission + producer, no route, no dial.
        if is_self {
            let Some(self_stream) = self.self_stream.as_ref() else {
                return Err(UpstreamError::Unavailable);
            };
            return match self_stream.open(call, &prepared, &trace).await {
                Ok(source) => {
                    self.record(&target, &trace, 200, elapsed_ms()).await;
                    Ok(source)
                }
                Err(outcome) => {
                    self.record(&target, &trace, 502, elapsed_ms()).await;
                    Err(UpstreamError::Refused(outcome.message))
                }
            };
        }

        // 7. Remote target: one grant-framed stream dial under the one-shot route.
        let Some(dialer) = self.dialer.as_ref() else {
            return Err(UpstreamError::Unavailable);
        };
        match dialer
            .dial_stream(
                self.control.own_peer(),
                &target,
                &prepared,
                call,
                &trace,
                now_ms,
            )
            .await
        {
            Ok(source) => {
                self.record(&target, &trace, 200, elapsed_ms()).await;
                Ok(source)
            }
            Err(StreamDialError::PreDial | StreamDialError::Unavailable) => {
                Err(UpstreamError::Unavailable)
            }
            Err(StreamDialError::Timeout) => {
                self.record(&target, &trace, 504, elapsed_ms()).await;
                Err(UpstreamError::Timeout)
            }
            Err(StreamDialError::Transport) => {
                self.record(&target, &trace, 503, elapsed_ms()).await;
                Err(UpstreamError::Unavailable)
            }
            Err(StreamDialError::BadAnswer) => {
                self.record(&target, &trace, 502, elapsed_ms()).await;
                Err(UpstreamError::Refused("bad_answer".to_owned()))
            }
        }
    }
}

impl TerminalStreamOpener for ProductionTerminalStreams {
    fn open_terminal<'a>(
        &'a self,
        call: EntryCall,
        expected_device: &'a str,
    ) -> UpstreamFuture<'a, Result<MeshStreamSource, UpstreamError>> {
        Box::pin(self.open(call, expected_device))
    }
}

/// Validate the assembled stream call against the path's expected device: `GET`, the
/// `terminal.stream` route, and exactly `/terminal/<expected device>/<non-empty session>/stream`.
/// Returns the session id on success.
fn validated_path(call: &EntryCall, expected_device: &str) -> Option<String> {
    let body = &call.body;
    let method = body.get("method").and_then(Value::as_str)?;
    let route = body.get("route").and_then(Value::as_str)?;
    let path = body.get("path").and_then(Value::as_str)?;
    if method != "GET" || route != STREAM_ROUTE {
        return None;
    }
    let segments: Vec<&str> = path.split('/').collect();
    match segments.as_slice() {
        ["", "terminal", device, session, "stream"]
            if *device == expected_device && !session.is_empty() =>
        {
            Some((*session).to_owned())
        }
        _ => None,
    }
}

/// Rewrite the validated path to the canonical lowercase wire id the control role resolved, so the
/// target's expected-device check sees the canonical id even when the caller presented hex in
/// another case. Every other body member (the cursor, headers, assertion, request id) is untouched.
fn canonical_call(mut call: EntryCall, wire_id: &str, session: &str) -> EntryCall {
    if let Some(body) = call.body.as_object_mut() {
        body.insert(
            "path".to_owned(),
            Value::String(format!("/terminal/{wire_id}/{session}/stream")),
        );
    }
    call
}
