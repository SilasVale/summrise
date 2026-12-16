//! The entry's two bootstrap calls to the control plane.
//!
//! A browser that is not signed in yet has nothing this device can verify offline, so the entry
//! asks the control plane exactly two questions: `auth.exchange` (a typed token or a one-time
//! code becomes an assertion and a refresh token) and `auth.refresh` (a refresh token becomes a
//! fresh assertion, or is revoked). Operator control rows are served in-process by the hub
//! entry's control router; there is no third call and no control relay (`entry.request.v1` for
//! control is gone).
//!
//! The trait is the seam a unit test drives: the production implementation is the in-process
//! control plane (`LocalControlPlane`), and a test's fake counts the calls it saw, which is how
//! "a valid cookie is verified without any upstream call" is asserted rather than assumed.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use summrise_protocol::principal::Role;
use summrise_protocol::{
    EntryCall, EntryReply, EntryStreamFrame, StreamKind, ENTRY_OP_EXCHANGE, ENTRY_OP_REFRESH,
};

use crate::entry::stream::StreamSource;

/// A boxed future, so the trait stays object-safe without an `async-trait` dependency.
pub(crate) type UpstreamFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How many frames one stream's delivery channel holds before the stream is deregistered.
///
/// The channel is bounded and delivery is a `try_send`: a full one deregisters the stream and
/// closes its sender, so the serve loop never waits on a slow consumer (GU-N3-3).
///
/// Moved here from `console_entry::stream` in S2 so the target's local stream producer and the
/// mesh source share one definition; `console_entry` re-exports it until S5 P4 retires the
/// console link.
pub(crate) const STREAM_CHANNEL_SLOTS: usize = 64;

/// Why a stream's delivery channel closed with no terminal frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamFail {
    /// The registry deregistered the stream or the link went away: no terminal frame follows.
    Closed,
}

/// Why an upstream call did not produce a usable answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpstreamError {
    /// No console channel is live: the device is between connections.
    Unavailable,
    /// The console was asked but did not answer inside the bound.
    Timeout,
    /// The console refused the call with one closed code.
    Refused(String),
    /// The answer was not a well-formed entry reply for this call.
    Malformed,
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpstreamError::Unavailable => f.write_str("the control plane is not connected"),
            UpstreamError::Timeout => f.write_str("the control plane did not answer"),
            UpstreamError::Refused(code) => write!(f, "the control plane refused: {code}"),
            UpstreamError::Malformed => f.write_str("the control plane answered malformed data"),
        }
    }
}

/// One call to the control plane, as the entry makes it.
pub(crate) trait ControlPlane: Send + Sync {
    /// Ask one bounded question and wait for its correlated answer.
    fn call<'a>(&'a self, call: EntryCall)
        -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>>;
}

/// What a successful exchange or refresh hands the browser.
#[derive(Clone, Debug)]
pub(crate) struct EntryCredential {
    /// The compact assertion envelope JSON the cookie carries.
    pub(crate) assertion: String,
    /// The refresh token, 64 hex. Only its hash is stored.
    pub(crate) refresh: String,
    /// When the assertion expires.
    pub(crate) expires_at_ms: u64,
    /// The principal the control plane signed for.
    pub(crate) principal_id: String,
    /// The workspace it belongs to, hex.
    pub(crate) workspace: String,
    /// The role it acts with.
    pub(crate) role: Role,
    /// The workspace epoch it carries.
    pub(crate) epoch: u64,
}

/// Ask the control plane to exchange an operator token or a login code.
pub(crate) async fn exchange(
    control: &dyn ControlPlane,
    holder: &str,
    credential: ExchangeCredential<'_>,
) -> Result<EntryCredential, UpstreamError> {
    let credential = match credential {
        ExchangeCredential::Token(token) => json!({ "token": token }),
        ExchangeCredential::Code(code) => json!({ "code": code }),
    };
    let body = json!({ "holder": holder, "credential": credential });
    let reply = control
        .call(EntryCall::new(ENTRY_OP_EXCHANGE, body))
        .await?;
    read_credential(reply)
}

/// The one credential an exchange redeems.
#[derive(Clone, Copy)]
pub(crate) enum ExchangeCredential<'a> {
    /// The operator's typed token.
    Token(&'a str),
    /// A one-time sign-in code.
    Code(&'a str),
}

/// Ask the control plane for a fresh assertion from a refresh token, or revoke it.
///
/// Rotation answers one credential; a revocation answers `{"revoked":true}` and is returned as
/// [`RefreshAnswer::Revoked`], never misread as malformed data.
///
/// A revocation is best effort by contract: the caller clears its own cookies either way, and a
/// control plane that cannot be reached leaves the refresh to expire on its own.
pub(crate) async fn refresh(
    control: &dyn ControlPlane,
    holder: &str,
    refresh: &str,
    revoke: bool,
    assertion: Option<&str>,
) -> Result<RefreshAnswer, UpstreamError> {
    let mut body = json!({ "holder": holder, "refresh": refresh, "revoke": revoke });
    if let Some(assertion) = assertion {
        body["assertion"] = Value::String(assertion.to_owned());
    }
    let reply = control.call(EntryCall::new(ENTRY_OP_REFRESH, body)).await?;
    if revoke {
        read_revocation(reply)
    } else {
        read_credential(reply).map(RefreshAnswer::Credential)
    }
}

/// What one `auth.refresh` answer was: a rotated credential or a completed revocation.
#[derive(Clone, Debug)]
pub(crate) enum RefreshAnswer {
    /// A rotation answered a fresh assertion and refresh credential.
    Credential(EntryCredential),
    /// A revocation removed the control row and answered `{"revoked":true}`.
    Revoked,
}

/// Read the answer of an exchange/refresh: one credential, or the closed refusal code.
fn read_credential(reply: EntryReply) -> Result<EntryCredential, UpstreamError> {
    if let Some(error) = refusal(&reply) {
        return Err(error);
    }
    let text = |name: &str| reply.body.get(name).and_then(Value::as_str);
    let assertion = text("assertion").ok_or(UpstreamError::Malformed)?;
    let refresh = text("refresh").ok_or(UpstreamError::Malformed)?;
    let principal_id = text("principal_id").ok_or(UpstreamError::Malformed)?;
    let workspace = text("workspace").ok_or(UpstreamError::Malformed)?;
    let role = text("role")
        .and_then(|role| Role::parse(role).ok())
        .ok_or(UpstreamError::Malformed)?;
    let expires_at_ms = reply
        .body
        .get("expires_at_ms")
        .and_then(Value::as_u64)
        .ok_or(UpstreamError::Malformed)?;
    let epoch = reply
        .body
        .get("epoch")
        .and_then(Value::as_u64)
        .ok_or(UpstreamError::Malformed)?;
    Ok(EntryCredential {
        assertion: assertion.to_owned(),
        refresh: refresh.to_owned(),
        expires_at_ms,
        principal_id: principal_id.to_owned(),
        workspace: workspace.to_owned(),
        role,
        epoch,
    })
}

/// Read a revocation answer: the closed refusal, or `{"revoked":true}` as success.
fn read_revocation(reply: EntryReply) -> Result<RefreshAnswer, UpstreamError> {
    if let Some(error) = refusal(&reply) {
        return Err(error);
    }
    if reply.body.get("revoked") == Some(&Value::Bool(true)) {
        Ok(RefreshAnswer::Revoked)
    } else {
        Err(UpstreamError::Malformed)
    }
}

/// The closed refusal code an unsuccessful entry reply carries, if it was not ok.
fn refusal(reply: &EntryReply) -> Option<UpstreamError> {
    if reply.ok {
        return None;
    }
    let code = reply
        .body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("upstream_refused");
    Some(UpstreamError::Refused(code.to_owned()))
}

/// The entry's first production [`StreamSource`]: the receiving half of one registered stream.
///
/// The registry in [`crate::console_entry`] owns the sender and the correlation id; this is what
/// the relay's `fanout` drives. It invents no frame and no cursor: a chunk is decoded and handed
/// on, `end` is a clean finish, and `error`, an undecodable payload or a channel that closed with
/// no terminal frame are all one failure (`Some(Err(()))`, GU-N3-2).
pub(crate) struct ConsoleStreamSource {
    /// The route this stream targets. A label for records only: the open frame already carried
    /// the route, so it plays no part in addressing.
    #[allow(dead_code)]
    route: String,
    /// Frames the registry queues for this source.
    rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
    /// Deregisters this stream when the source is dropped, so a relay that ends by idle leaves
    /// no registry row behind (R5). `None` for a source built without a registry.
    cleanup: Option<Box<dyn FnOnce() + Send + 'static>>,
    /// The uplink write half of this same stream, when the console link's seam opened it.
    up: Option<crate::console_entry::StreamUp>,
}

impl ConsoleStreamSource {
    /// The source over one opened stream's receiver, labelled with its route.
    // Frozen for N5 (`l433` §1.2.3/§4); the production seam opens through [`Self::with_cleanup`].
    #[allow(dead_code)]
    pub(crate) fn new(
        route: String,
        rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
    ) -> Self {
        Self {
            route,
            rx,
            cleanup: None,
            up: None,
        }
    }

    /// [`Self::new`] plus the deregistration a dropped source runs. The closure owns whatever the
    /// registry needs (its tables and the stream id), so the source keeps no second copy of them.
    pub(crate) fn with_cleanup(
        route: String,
        rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
        cleanup: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self {
            route,
            rx,
            cleanup: Some(Box::new(cleanup)),
            up: None,
        }
    }

    /// Attach the uplink write half of this same stream (the console link's seam does).
    pub(crate) fn with_up(mut self, up: crate::console_entry::StreamUp) -> Self {
        self.up = Some(up);
        self
    }

    /// The uplink write half, when this source has one: a clone shares the stream's one id.
    // The N7 frames handler takes the write half from the source; this lane only tests it.
    #[allow(dead_code)]
    pub(crate) fn up(&self) -> Option<crate::console_entry::StreamUp> {
        self.up.clone()
    }

    /// The route label, for tests of the production seam.
    #[cfg(test)]
    pub(crate) fn route(&self) -> &str {
        &self.route
    }
}

impl Drop for ConsoleStreamSource {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

/// Decode one downstream stream frame into the fanout shape both stream sources
/// share: chunk bytes, clean end, or failure. An undecodable chunk payload is a
/// failure, never a silent skip.
fn stream_frame_chunk(frame: EntryStreamFrame) -> Option<Result<Arc<[u8]>, ()>> {
    match frame.kind {
        StreamKind::Chunk => match frame
            .body_b64
            .as_deref()
            .map(|text| crate::mcp::BASE64.decode(text))
        {
            Some(Ok(bytes)) => Some(Ok(Arc::from(bytes))),
            _ => Some(Err(())),
        },
        StreamKind::End => None,
        StreamKind::Error => Some(Err(())),
    }
}

impl StreamSource for ConsoleStreamSource {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        match self.rx.recv().await {
            Some(Ok(frame)) => stream_frame_chunk(frame),
            // A close with no terminal frame is a broken link, never a clean end.
            Some(Err(StreamFail::Closed)) | None => Some(Err(())),
        }
    }
}

/// The seq discipline of one mesh stream, transplanted from the console link's
/// `route_stream` registry rule: the first frame is seq 0, each next exactly one
/// more; a skipped, repeated or backward sequence — or an invalid frame — fails
/// the stream as an error terminal and is never delivered; frames after a
/// terminal frame are dropped.
#[derive(Default)]
#[cfg_attr(not(test), allow(dead_code))] // the source's reader uses it; the console route does not
pub(crate) struct MeshSeqGuard {
    expected: u64,
    finished: bool,
}

/// What the reader task does with one arrived stream frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum MeshSeqDecision {
    /// Deliver it, in order.
    Deliver,
    /// Fail the stream (invalid shape or broken seq): deliver the failure.
    Fail,
    /// Drop it silently (already finished).
    Drop,
}

#[cfg_attr(not(test), allow(dead_code))]
impl MeshSeqGuard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn decide(&mut self, frame: &EntryStreamFrame) -> MeshSeqDecision {
        if self.finished {
            return MeshSeqDecision::Drop;
        }
        if frame.validate().is_err() || frame.seq != self.expected {
            self.finished = true;
            return MeshSeqDecision::Fail;
        }
        self.expected = self.expected.saturating_add(1);
        if !matches!(frame.kind, StreamKind::Chunk) {
            self.finished = true;
        }
        MeshSeqDecision::Deliver
    }
}

/// The entry's mesh [`StreamSource`] (C5a-S3): the receiving half of one
/// `Kind::Stream` channel to a target, through the same bounded delivery
/// channel and seq discipline as the console link's source.
///
/// A reader task owns the channel's recv half: it validates each
/// `entry_stream` frame (`validate()` + seq continuity, `route_stream`'s rule)
/// and `try_send`s it into a [`STREAM_CHANNEL_SLOTS`]-bounded channel — a full
/// channel deregisters the stream (the reader stops, the source drains what
/// was queued and then fails, GU-N3-3's transplant). A pre-open refusal
/// arrives as a `Kind::Res` error frame and reads as the same failure. The
/// send half is kept alive for the source's life: dropping it would half-close
/// the channel's entry→target direction and end the stream at the target. The
/// terminal route writes nothing upstream (frames relay/upstream is retired
/// with the Ops surface, final-architecture 2026-12-15 §1.3).
pub(crate) struct MeshStreamSource {
    #[allow(dead_code)]
    route: String,
    rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
    /// Kept alive only; see the type docs.
    #[allow(dead_code)]
    send: Option<summrise_mesh::ChannelSendHalf>,
    reader: Option<tokio::task::JoinHandle<()>>,
    /// The producer's cancellation flag, for a source fed by an in-process producer (the hub's
    /// own device, S2). Dropping the source flips it before the reader is aborted, so the
    /// producer writes its one audit end within its park bound instead of waiting for a send to
    /// fail on a quiet stream.
    cancel: Option<Arc<AtomicBool>>,
}

impl MeshStreamSource {
    /// The source over one opened mesh stream's split channel.
    pub(crate) fn from_channel(
        route: String,
        send: summrise_mesh::ChannelSendHalf,
        mut recv: summrise_mesh::ChannelRecvHalf,
    ) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        let reader = tokio::spawn(async move {
            let mut guard = MeshSeqGuard::new();
            'frames: loop {
                match recv.recv_frame().await {
                    Ok(frame) if frame.kind == summrise_mesh::Kind::Stream => {
                        let parsed = frame
                            .payload
                            .get("entry_stream")
                            .and_then(|value| serde_json::from_value(value.clone()).ok());
                        match parsed {
                            Some(entry_frame) => match guard.decide(&entry_frame) {
                                MeshSeqDecision::Deliver => {
                                    let terminal = !matches!(entry_frame.kind, StreamKind::Chunk);
                                    if tx.try_send(Ok(entry_frame)).is_err() {
                                        break 'frames;
                                    }
                                    if terminal {
                                        break 'frames;
                                    }
                                }
                                MeshSeqDecision::Fail => {
                                    let _ = tx.try_send(Err(StreamFail::Closed));
                                    break 'frames;
                                }
                                MeshSeqDecision::Drop => {}
                            },
                            None => {
                                let _ = tx.try_send(Err(StreamFail::Closed));
                                break 'frames;
                            }
                        }
                    }
                    // A `Res` here is the pre-open refusal (the unary answer's
                    // shape): no chunk was ever admitted, so it is a failure.
                    Ok(frame) if frame.kind == summrise_mesh::Kind::Res => {
                        let _ = tx.try_send(Err(StreamFail::Closed));
                        break 'frames;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        let _ = tx.try_send(Err(StreamFail::Closed));
                        break 'frames;
                    }
                }
            }
        });
        Self {
            route,
            rx,
            send: Some(send),
            reader: Some(reader),
            cancel: None,
        }
    }

    /// [`Self::from_channel`] over a dialed stream: the production seam.
    pub(crate) fn from_dialed(route: String, dialed: crate::mesh::DialedStream) -> Self {
        Self::from_channel(route, dialed.send, dialed.recv)
    }

    /// The source over an in-process producer's channel (S2's self target): `cancel` is the
    /// producer's cancellation flag, set when this source is dropped.
    pub(crate) fn from_local_receiver(
        route: String,
        rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            route,
            rx,
            send: None,
            reader: None,
            cancel: Some(cancel),
        }
    }

    /// A source over a bare receiver, for tests of the decode mapping.
    #[cfg(test)]
    pub(crate) fn from_receiver(
        route: String,
        rx: tokio::sync::mpsc::Receiver<Result<EntryStreamFrame, StreamFail>>,
    ) -> Self {
        Self {
            route,
            rx,
            send: None,
            reader: None,
            cancel: None,
        }
    }
}

impl Drop for MeshStreamSource {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::SeqCst);
        }
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
    }
}

impl StreamSource for MeshStreamSource {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        match self.rx.recv().await {
            Some(Ok(frame)) => stream_frame_chunk(frame),
            Some(Err(StreamFail::Closed)) | None => Some(Err(())),
        }
    }
}

/// The terminal handler's opener seam (C5a-S3, production-wired by S2): open one
/// terminal stream given the assembled `stream.request` call and the device the
/// path names.
///
/// S2's [`crate::entry::terminal::ProductionTerminalStreams`] is the only production
/// implementation: it resolves the device against the hub control role, mints the
/// one-tool `terminal.read` child grant (and a one-shot route for a remote target),
/// dials the mesh grant stream door, or serves the hub's own device through the same
/// target admission/producer in-process. There is no console fallback: a door with no
/// opener answers the closed `503 entry_upstream_unavailable`.
pub(crate) trait TerminalStreamOpener: Send + Sync {
    /// Open the stream the call names, or say why the upstream could not.
    fn open_terminal<'a>(
        &'a self,
        call: EntryCall,
        expected_device: &'a str,
    ) -> UpstreamFuture<'a, Result<MeshStreamSource, UpstreamError>>;
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// A control plane that answers from a script and counts what it was asked.
    #[derive(Default)]
    pub(crate) struct FakeControlPlane {
        calls: AtomicUsize,
        /// Replies in order; an empty script answers [`UpstreamError::Unavailable`].
        script: Mutex<Vec<Result<EntryReply, UpstreamError>>>,
        /// Every call body the fake saw, so a test can read what was sent.
        seen: Mutex<Vec<EntryCall>>,
        /// How long each answer takes, so a test can overlap two requests.
        delay: std::time::Duration,
    }

    impl FakeControlPlane {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn answer(&self, replies: Vec<Result<EntryReply, UpstreamError>>) {
            *self.script.lock().unwrap() = replies;
        }

        pub(crate) fn with_delay(self, delay: std::time::Duration) -> Self {
            Self { delay, ..self }
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        pub(crate) fn seen(&self) -> Vec<EntryCall> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl ControlPlane for FakeControlPlane {
        fn call<'a>(
            &'a self,
            call: EntryCall,
        ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push(call);
            let reply = {
                let mut script = self.script.lock().unwrap();
                if script.is_empty() {
                    Err(UpstreamError::Unavailable)
                } else {
                    script.remove(0)
                }
            };
            let delay = self.delay;
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                reply
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeControlPlane;
    use super::*;

    fn credential_reply() -> EntryReply {
        EntryReply::ok(json!({
            "assertion": "{\"assertion\":{}}",
            "refresh": "ab".repeat(32),
            "expires_at_ms": 5_000,
            "principal_id": "00".repeat(16),
            "workspace": "07".repeat(16),
            "role": "operator",
            "epoch": 3,
        }))
    }

    #[tokio::test]
    async fn an_exchange_names_the_credential_and_reads_one_reply() {
        let control = FakeControlPlane::new();
        control.answer(vec![Ok(credential_reply())]);
        let holder = "cd".repeat(32);
        let credential = exchange(&control, &holder, ExchangeCredential::Token("tok"))
            .await
            .expect("an answer");
        assert_eq!(credential.role, Role::Operator);
        assert_eq!(credential.epoch, 3);
        let seen = control.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].op, ENTRY_OP_EXCHANGE);
        assert_eq!(seen[0].body["holder"], holder);
        assert_eq!(seen[0].body["credential"]["token"], "tok");
    }

    #[tokio::test]
    async fn a_refusal_and_a_malformed_reply_are_distinct_errors() {
        let control = FakeControlPlane::new();
        control.answer(vec![
            Ok(EntryReply::refused("bad_credential")),
            Ok(EntryReply::ok(json!({"assertion": "x"}))),
        ]);
        assert_eq!(
            refresh(&control, "cd", "ef", false, None).await.err(),
            Some(UpstreamError::Refused("bad_credential".to_owned()))
        );
        assert_eq!(
            refresh(&control, "cd", "ef", true, None).await.err(),
            Some(UpstreamError::Malformed),
            "an ok reply that is neither a credential (rotate) nor revoked:true (revoke) is malformed"
        );
        assert_eq!(control.calls(), 2);
        assert!(control.seen()[1].body["revoke"].as_bool().unwrap_or(false));
    }

    #[tokio::test]
    async fn a_successful_revocation_is_a_success_and_a_refusal_stays_closed() {
        let control = FakeControlPlane::new();
        control.answer(vec![
            Ok(EntryReply::ok(json!({ "revoked": true }))),
            Ok(EntryReply::ok(json!({ "revoked": false }))),
            Ok(EntryReply::refused("bad_refresh")),
            Ok(EntryReply::ok(json!({ "revoked": true }))),
        ]);
        assert!(
            matches!(
                refresh(&control, "cd", "ef", true, None).await,
                Ok(RefreshAnswer::Revoked)
            ),
            "a successful revoke is not parsed as malformed data"
        );
        assert_eq!(
            refresh(&control, "cd", "ef", true, None).await.err(),
            Some(UpstreamError::Malformed),
            "revoked must be boolean true"
        );
        assert_eq!(
            refresh(&control, "cd", "ef", true, None).await.err(),
            Some(UpstreamError::Refused("bad_refresh".to_owned())),
            "a revocation refusal stays closed"
        );
        assert_eq!(
            refresh(&control, "cd", "ef", false, None).await.err(),
            Some(UpstreamError::Malformed),
            "a rotate never accepts a revocation body"
        );
        assert_eq!(control.calls(), 4);
        assert_eq!(control.seen()[0].body["revoke"], true);
    }

    // ---- N3: the production stream source (C3-6) ----

    use crate::entry::stream::StreamSource;
    use std::sync::Arc;
    use summrise_protocol::{EntryStreamFrame, StreamKind, ENTRY_CALL_VERSION};

    fn chunk(seq: u64, bytes: &[u8]) -> EntryStreamFrame {
        EntryStreamFrame {
            v: ENTRY_CALL_VERSION,
            kind: StreamKind::Chunk,
            seq,
            body_b64: Some(crate::mcp::BASE64.encode(bytes)),
            code: None,
        }
    }

    fn end(seq: u64) -> EntryStreamFrame {
        EntryStreamFrame {
            v: ENTRY_CALL_VERSION,
            kind: StreamKind::End,
            seq,
            body_b64: None,
            code: None,
        }
    }

    fn error(seq: u64) -> EntryStreamFrame {
        EntryStreamFrame {
            v: ENTRY_CALL_VERSION,
            kind: StreamKind::Error,
            seq,
            body_b64: None,
            code: Some("upstream_refused".to_owned()),
        }
    }

    #[allow(clippy::type_complexity)]
    fn stream_source() -> (
        ConsoleStreamSource,
        tokio::sync::mpsc::Sender<Result<EntryStreamFrame, StreamFail>>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        (ConsoleStreamSource::new("cdp-1".to_owned(), rx), tx)
    }

    /// R2: chunk decodes to bytes, end closes cleanly, error fails - the fanout shape.
    #[tokio::test]
    async fn the_three_stream_kinds_map_to_the_fanout_shape() {
        let (mut source, tx) = stream_source();
        assert_eq!(source.route, "cdp-1");
        tx.send(Ok(chunk(0, b"hi"))).await.expect("queued");
        assert_eq!(
            source.next_chunk().await,
            Some(Ok(Arc::from(b"hi".as_slice())))
        );
        tx.send(Ok(end(1))).await.expect("queued");
        assert_eq!(source.next_chunk().await, None);
    }

    /// R2: an error frame, an undecodable payload and a closed channel all read as failure;
    /// a close with no terminal frame is never a clean end (GU-N3-2).
    #[tokio::test]
    async fn an_error_a_bad_payload_and_a_closed_channel_all_fail() {
        let (mut source, tx) = stream_source();
        tx.send(Ok(error(0))).await.expect("queued");
        assert_eq!(source.next_chunk().await, Some(Err(())));

        let (mut source, tx) = stream_source();
        tx.send(Ok(EntryStreamFrame {
            body_b64: Some("not base64 !!".to_owned()),
            ..chunk(0, b"")
        }))
        .await
        .expect("queued");
        assert_eq!(source.next_chunk().await, Some(Err(())));

        let (mut source, tx) = stream_source();
        tx.send(Err(StreamFail::Closed)).await.expect("queued");
        assert_eq!(source.next_chunk().await, Some(Err(())));

        let (mut source, tx) = stream_source();
        tx.send(Ok(chunk(0, b"hi"))).await.expect("queued");
        assert_eq!(
            source.next_chunk().await,
            Some(Ok(Arc::from(b"hi".as_slice())))
        );
        drop(tx);
        assert_eq!(source.next_chunk().await, Some(Err(())));
    }

    // ---- C5a-S3: the mesh stream source's seq discipline and decode mapping ----

    /// The seq guard delivers 0,1,2… in order and drops everything after a
    /// terminal frame (the console link's `route_stream` rule, transplanted).
    #[test]
    fn the_seq_guard_delivers_in_order_and_drops_after_the_terminal_frame() {
        let mut guard = MeshSeqGuard::new();
        assert_eq!(guard.decide(&chunk(0, b"a")), MeshSeqDecision::Deliver);
        assert_eq!(guard.decide(&chunk(1, b"b")), MeshSeqDecision::Deliver);
        assert_eq!(guard.decide(&end(2)), MeshSeqDecision::Deliver);
        assert_eq!(guard.decide(&chunk(3, b"late")), MeshSeqDecision::Drop);
        assert_eq!(guard.decide(&end(4)), MeshSeqDecision::Drop);
    }

    /// A skipped or repeated seq, or an invalid frame shape, fails the stream
    /// as its error terminal — never delivered — and everything after is dropped.
    #[test]
    fn the_seq_guard_fails_a_skip_a_duplicate_and_an_invalid_frame() {
        let mut skipped = MeshSeqGuard::new();
        assert_eq!(skipped.decide(&chunk(0, b"a")), MeshSeqDecision::Deliver);
        assert_eq!(skipped.decide(&chunk(2, b"c")), MeshSeqDecision::Fail);
        assert_eq!(skipped.decide(&chunk(3, b"d")), MeshSeqDecision::Drop);

        let mut repeated = MeshSeqGuard::new();
        assert_eq!(repeated.decide(&chunk(0, b"a")), MeshSeqDecision::Deliver);
        assert_eq!(repeated.decide(&chunk(0, b"a")), MeshSeqDecision::Fail);

        let mut invalid = MeshSeqGuard::new();
        let mut bad_version = chunk(0, b"a");
        bad_version.v = ENTRY_CALL_VERSION + 1;
        assert_eq!(invalid.decide(&bad_version), MeshSeqDecision::Fail);
        assert_eq!(invalid.decide(&chunk(1, b"b")), MeshSeqDecision::Drop);

        let mut errored = MeshSeqGuard::new();
        assert_eq!(errored.decide(&error(0)), MeshSeqDecision::Deliver);
        assert_eq!(errored.decide(&chunk(1, b"late")), MeshSeqDecision::Drop);
    }

    /// The mesh source over a bare receiver maps like the console source: chunk
    /// bytes, clean end only on an `end` frame, failure on error/closed — a
    /// channel that closes with no terminal frame is a failure, never a
    /// clean end (the mid-stream disconnect rule).
    #[tokio::test]
    async fn the_mesh_source_maps_frames_and_a_bare_close_fails() {
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        let mut source = MeshStreamSource::from_receiver("terminal.stream".to_owned(), rx);
        tx.send(Ok(chunk(0, b"hi"))).await.expect("queued");
        assert_eq!(
            source.next_chunk().await,
            Some(Ok(Arc::from(b"hi".as_slice())))
        );
        tx.send(Ok(end(1))).await.expect("queued");
        assert_eq!(source.next_chunk().await, None);

        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        let mut source = MeshStreamSource::from_receiver("terminal.stream".to_owned(), rx);
        tx.send(Ok(error(0))).await.expect("queued");
        assert_eq!(source.next_chunk().await, Some(Err(())));

        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_CHANNEL_SLOTS);
        let mut source = MeshStreamSource::from_receiver("terminal.stream".to_owned(), rx);
        tx.send(Ok(chunk(0, b"hi"))).await.expect("queued");
        assert_eq!(
            source.next_chunk().await,
            Some(Ok(Arc::from(b"hi".as_slice())))
        );
        drop(tx);
        assert_eq!(
            source.next_chunk().await,
            Some(Err(())),
            "a close with no terminal frame is a failure, not a clean end"
        );
    }
}
