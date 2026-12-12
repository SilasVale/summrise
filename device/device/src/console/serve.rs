//! The console serve loop: one socket, one owner, a task per in-flight frame.
//!
//! Extracted from `console.rs` (the serve-loop split): the loop that reads frames off the
//! channel, applies control facts in order, dispatches calls and subscriptions, and writes every
//! answer back through one [`Outbound`] queue. The connection that produces the socket (attempts,
//! backoff) and the endpoint it carries stay in `console.rs` and `endpoint.rs`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use super::follow::{lock_streams, spawn_events, spawn_follow, MAX_SUBSCRIPTIONS};
use super::ConsoleEndpoint;
use crate::mcp::{Arrival, Caller, DeviceServer};
use crate::node;
use crate::remote::{self, RemoteFrame};

/// The most frames the channel runs at once.
///
/// One machine, one console: the bound keeps a console that pipelines requests from spawning an
/// unbounded number of blocking commands, while still letting a slow tool be one call rather than
/// the whole channel. Measured on 2026-10-27 (14rjcr8): one `runs.exec` — an `scp` — ran 420 s, and
/// every frame behind it waited; the console recorded 504 for `host.facts`, `terminal.list` and the
/// run itself. A serial loop turned one slow command into an unanswerable device.
pub(super) const MAX_IN_FLIGHT_FRAMES: usize = 16;

/// How long a frame waits for one of the [`MAX_IN_FLIGHT_FRAMES`] permits before the device says
/// it is busy.
///
/// A request that cannot get a permit is not a request the device failed: the channel is running
/// every call it agreed to run. Parking it for as long as a slow tool takes would make a saturated
/// device indistinguishable from one that accepted the frame and forgot it — and the console's own
/// wait for an answer is 30 s, after which the operator reads a timeout with no reason. Five
/// seconds is longer than any handoff measured here (at most 2 of the 16 were ever in flight as of
/// 2026-11-06) and short enough that the retry the sentence asks for is still useful.
const IN_FLIGHT_WAIT: Duration = Duration::from_secs(5);

/// The JSON-RPC code a frame answers when no permit was free inside [`IN_FLIGHT_WAIT`].
///
/// It is not [`remote::GRANT_REFUSAL_CODE`]: the frame's grant may be perfectly good, the device
/// just could not run the call now. The console forwards this envelope to its client unchanged, so
/// the page reads [`DEVICE_BUSY_MESSAGE`] rather than a 30 s timeout.
pub(super) const DEVICE_BUSY_CODE: i32 = -32003;

/// The sentence a client reads when the channel is at [`MAX_IN_FLIGHT_FRAMES`].
pub(super) const DEVICE_BUSY_MESSAGE: &str =
    "the device is busy: too many requests are already running; retry shortly";

/// How many finished frames may wait for the socket before a task waits for the loop.
const OUTGOING_FRAMES: usize = 64;

/// One frame on its way to the console.
///
/// **A FOLLOW PUSH IS RELEASED BY THE WRITER, NOT BY THE QUEUE.** A tool answer is done once it is
/// in the queue; a follow's push carries the sender that says the socket took it, and the follow
/// waits for that before producing its next chunk. That one-frame window is what bounds a lagging
/// follow's outbound queue: a console that stops reading can make the writer wait, but it cannot
/// make the follow stack megabytes of pushed frames in front of an answer.
pub(crate) enum Outbound {
    /// A tool answer, a subscribe ack, a refusal, or the sentence that stops a subscription.
    Answer(Value),
    /// One followed terminal frame, and the release the follow waits on.
    Push {
        value: Value,
        written: tokio::sync::oneshot::Sender<()>,
    },
}

impl Outbound {
    /// The frame the socket writes, and the release a follow waits on when it is a push.
    pub(super) fn release(self) -> (Value, Option<tokio::sync::oneshot::Sender<()>>) {
        match self {
            Outbound::Answer(value) => (value, None),
            Outbound::Push { value, written } => (value, Some(written)),
        }
    }
}

/// Serve one socket until it closes, then return whether it carried any frame.
///
/// The socket is generic over the WebSocket stream so a test can drive this loop over an in-memory
/// pipe with a reader it controls. That is not cosmetic: a loopback socket buffers megabytes before
/// it pushes back (measured: 57 32 KiB frames accepted by an unread peer), so a test on a real
/// socket cannot make the writer wait the way a console that stops reading does.
pub(super) async fn serve<S>(
    socket: S,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
    last_channel_activity: &mut Option<std::time::Instant>,
) -> bool
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let in_flight = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
    serve_with_in_flight(
        socket,
        endpoint,
        server,
        key,
        in_flight,
        last_channel_activity,
    )
    .await
}

/// [`serve`] with its in-flight semaphore supplied.
///
/// The semaphore is a parameter so a test can take every permit before the loop opens and prove the
/// busy answer directly; in a real saturation the moment a permit frees is the running tools'
/// business, which is exactly the timing a bound's test must not depend on. Production calls
/// [`serve`], which builds a fresh semaphore per socket, so the serving loop itself is unchanged.
pub(super) async fn serve_with_in_flight<S>(
    mut socket: S,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
    in_flight: std::sync::Arc<tokio::sync::Semaphore>,
    last_channel_activity: &mut Option<std::time::Instant>,
) -> bool
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let mut served = false;
    // The host report rides the same socket as the request/answer traffic: one frame on connect (the
    // first tick fires immediately) and one a minute after. It is unsolicited, which is the point —
    // the console knows what the machine is without asking for a grant.
    let mut host = tokio::time::interval(std::time::Duration::from_secs(60));
    host.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A frame is answered by its own task, and the answer comes back here: the socket has one owner,
    // so a ping is still answered while a tool is running, and one slow tool cannot stop the channel.
    let (outgoing, mut answers) = tokio::sync::mpsc::channel::<Outbound>(OUTGOING_FRAMES);
    // The entry door's two bootstrap calls ride this same socket: install the request half so a
    // browser sign-in can reach the control plane while this channel is live.
    crate::console_entry::install(crate::console_entry::EntryLink::new(outgoing.clone()));
    // The stop signal of every live subscription on this socket. Dropping a sender stops its task;
    // dropping the whole map (the socket closed) stops them all.
    let streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    loop {
        tokio::select! {
            _ = host.tick() => {
                // The first frame after a loss is the only honest place for the gap: it is derived
                // from the device's own observation and spent here so no later tick replays it.
                let gap_ms = last_channel_activity
                    .as_ref()
                    .map(|at| crate::host::gap_ms_saturating(at.elapsed()));
                let data_dir = server.store().data_dir();
                // An ordinary tick uses the old frame verbatim; only the reconnect frame carries
                // the additive key, so an old console sees today's bytes on every other minute.
                let text = match gap_ms {
                    Some(gap) => crate::host::frame_with_channel_gap(data_dir, Some(gap)),
                    None => crate::host::frame(data_dir),
                };
                // Advertise the control state this build understands and the epoch it applied.
                // An old console ignores both additive members; a console that knows them sends
                // signed epoch facts only here and clears the one this report acknowledges.
                let text = status_frame(
                    &text,
                    crate::node::current_pin().map(|pin| pin.grant_epoch()),
                    server.revocations().epoch(),
                );
                let sent = socket.send(Message::text(text)).await;
                match sent {
                    Ok(()) => {
                        last_channel_activity.take();
                    }
                    Err(error) => {
                        eprintln!("summrise-device: the host report could not be sent: {error}");
                        break;
                    }
                }
            }
            answer = answers.recv() => {
                // `outgoing` is held by this loop, so the channel closes only when the loop does.
                let Some(answer) = answer else {
                    break;
                };
                let (value, written) = answer.release();
                let sent = socket.send(Message::text(value.to_string())).await;
                // Release the follow's next chunk only once this frame is on the wire (or failed):
                // this ack is the write bound, and a follow may have at most one frame in the queue.
                if let Some(written) = written {
                    let _ = written.send(());
                }
                if let Err(error) = sent {
                    eprintln!("summrise-device: the console channel write failed: {error}");
                    break;
                }
            }
            message = socket.next() => {
                let Some(message) = message else {
                    break;
                };
                match message {
                    Ok(Message::Text(text)) => {
                        served = true;
                        let parsed: Option<remote::RemoteFrame> = serde_json::from_str(&text).ok();
                        // A control fact is applied inline, before any later frame on this channel
                        // can be spawned: the pin it confirms must be visible to the next call's
                        // admission, and a spawned task would race that call.
                        if let Some(frame) = parsed.as_ref() {
                            if frame.control.is_some() || frame.revocations.is_some() {
                                handle_control(frame, key, server.revocations());
                                continue;
                            }
                        }
                        // An entry stream frame is the downstream half of a call this device
                        // made: route it to its registered stream by id and nothing else. The
                        // stream route goes first so a malformed frame carrying both members is
                        // delivered exactly once.
                        if crate::console_entry::deliver_stream(&text) {
                            continue;
                        }
                        // An entry reply is the answer to a call this device made, not a frame to
                        // serve: route it to its waiter by id and nothing else.
                        if crate::console_entry::deliver_reply(&text) {
                            continue;
                        }
                        match parsed {
                            Some(frame) if frame.subscribe.is_some() => {
                                // A subscription is a long-lived frame, so it is counted against
                                // its own cap rather than the in-flight semaphore a one-shot call
                                // takes.
                                if lock_streams(&streams).len() >= MAX_SUBSCRIPTIONS {
                                    let refusal = json!({
                                        "id": frame.id,
                                        "error": json!({
                                            "jsonrpc": "2.0",
                                            "id": frame.id,
                                            "error": {
                                                "code": -32000,
                                                "message": "this device already holds the maximum number of terminal subscriptions",
                                            },
                                        }),
                                    });
                                    let outgoing = outgoing.clone();
                                    tokio::spawn(async move {
                                        let _ = outgoing.send(Outbound::Answer(refusal)).await;
                                    });
                                } else {
                                    spawn_follow(
                                        frame,
                                        endpoint.clone(),
                                        server.clone(),
                                        key.copied(),
                                        outgoing.clone(),
                                        Arc::clone(&streams),
                                    );
                                }
                                continue;
                            }
                            Some(frame) if frame.events.is_some() => {
                                // A device-event subscription shares the terminal subscriptions'
                                // cap: both are one long-lived read on one socket.
                                if lock_streams(&streams).len() >= MAX_SUBSCRIPTIONS {
                                    let refusal = json!({
                                        "id": frame.id,
                                        "error": json!({
                                            "jsonrpc": "2.0",
                                            "id": frame.id,
                                            "error": {
                                                "code": -32000,
                                                "message": "this device already holds the maximum number of subscriptions",
                                            },
                                        }),
                                    });
                                    let outgoing = outgoing.clone();
                                    tokio::spawn(async move {
                                        let _ = outgoing.send(Outbound::Answer(refusal)).await;
                                    });
                                } else {
                                    spawn_events(
                                        frame,
                                        server.bus(),
                                        outgoing.clone(),
                                        Arc::clone(&streams),
                                    );
                                }
                                continue;
                            }
                            Some(frame) if frame.unsubscribe.is_some() => {
                                let sub = frame.unsubscribe.as_ref().map(|u| u.sub).unwrap_or(0);
                                let stopped = lock_streams(&streams).remove(&sub).is_some();
                                let reply = json!({
                                    "id": frame.id,
                                    "result": { "unsubscribed": stopped },
                                });
                                let outgoing = outgoing.clone();
                                tokio::spawn(async move {
                                    let _ = outgoing.send(Outbound::Answer(reply)).await;
                                });
                                continue;
                            }
                            _ => {}
                        }
                        let endpoint = endpoint.clone();
                        let server = server.clone();
                        let key = key.copied();
                        let outgoing = outgoing.clone();
                        let in_flight = in_flight.clone();
                        tokio::spawn(async move {
                            // The permit is taken here, not in the read loop: a saturated channel
                            // parks the task, and pings and the host report keep flowing. The wait
                            // for the permit is bounded: a full channel answers the frame instead
                            // of parking it until the console gives up.
                            let _permit =
                                match tokio::time::timeout(IN_FLIGHT_WAIT, in_flight.acquire_owned())
                                    .await
                                {
                                    Ok(Ok(permit)) => permit,
                                    // The semaphore is only closed with this loop, and the loop
                                    // owns the socket an answer would go out on.
                                    Ok(Err(_)) => return,
                                    Err(_) => {
                                        if let Some((reply, tool)) = busy_answer(&text) {
                                            // A refusal is a call, not a gap: the begin and end
                                            // lines say the console was answered, and why.
                                            server
                                                .audit_refused(
                                                    &tool,
                                                    "busy",
                                                    Arrival::Console,
                                                    None,
                                                )
                                                .await;
                                            let _ = outgoing
                                                .send(Outbound::Answer(reply))
                                                .await;
                                        }
                                        return;
                                    }
                                };
                            if let Some(reply) =
                                handle_frame(text.as_str(), &endpoint, &server, key.as_ref()).await
                            {
                                let _ = outgoing.send(Outbound::Answer(reply)).await;
                            }
                        });
                    }
                    Ok(Message::Ping(payload)) => {
                        let _ = socket.send(Message::Pong(payload)).await;
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        }
    }
    // The socket is gone: start counting this device's away time from the last channel activity we
    // observed. A still-pending claim is older (a reconnect that never sent a frame) and must not be
    // overwritten with a newer instant.
    if last_channel_activity.is_none() {
        *last_channel_activity = Some(std::time::Instant::now());
    }
    // The socket is gone: every follow task on it stops now rather than discovering it on its next
    // push. Dropping the senders is the whole mechanism.
    lock_streams(&streams).clear();
    served
}

/// The answer a frame gets when it waited [`IN_FLIGHT_WAIT`] for a permit and the channel was full.
///
/// The shape is the one a refused frame answers with — `{"id","error":jsonrpc_error(...)}` — so the
/// console's waiter is released and the page reads a sentence instead of timing out. The frame id
/// still correlates it. A frame that does not parse cannot be correlated, so it gets no answer (the
/// handler would not have answered it either). The returned tool is what the audit line names.
fn busy_answer(text: &str) -> Option<(Value, String)> {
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

/// Apply a signed control-state fact, or say the frame is not a control-only one.
///
/// A control frame is not a call: it is verified against the console key this device pins, raises
/// the monotonic `(workspace, epoch)` pin, and returns without an answer, an audit row or a journal
/// row. Every failure is silent for the same reason. A frame that mixes control with a call is
/// dropped as malformed, so no caller can hide work behind a control section.
pub(super) fn handle_control(
    frame: &RemoteFrame,
    key: Option<&VerifyingKey>,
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
        match revocations.apply(
            snapshot,
            key,
            &workspace,
            crate::http::now_ms().max(0) as u64,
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
    node::confirm_pin(
        &control.workspace,
        control.grant_epoch,
        crate::http::now_ms().max(0) as u64,
    );
    true
}

/// Handle one socket frame; `None` means the frame was malformed and cannot be correlated.
async fn handle_frame(
    text: &str,
    endpoint: &ConsoleEndpoint,
    server: &DeviceServer,
    key: Option<&VerifyingKey>,
) -> Option<Value> {
    let frame: RemoteFrame = match serde_json::from_str(text) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: the console sent a malformed frame: {error}");
            return None;
        }
    };

    // Control frames are handled before admission: they carry no call and write no row.
    if handle_control(&frame, key, server.revocations()) {
        return None;
    }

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
        .map(str::to_owned);

    let target = format!("mcp:{}", endpoint.device_id);
    let principal_door = remote::PrincipalDoor {
        target: &target,
        pin: crate::node::current_pin(),
        replay: server.principal_replay(),
        root_key: key.copied(),
    };
    let admitted = match remote::admit_with_principal(
        &frame,
        &endpoint.device_id,
        key,
        crate::http::now_ms(),
        remote::Transport::Console,
        server.nonces(),
        server.c1_verify().then_some(&principal_door),
    ) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            server
                .audit_refused(
                    tool.as_deref().unwrap_or("(unknown)"),
                    refusal.detail(),
                    Arrival::Console,
                    None,
                )
                .await;
            return Some(json!({
                "id": frame.id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    refusal.message(),
                ),
            }));
        }
    };

    let caller = match &admitted {
        remote::Admitted::Grant(envelope) => Caller::Granted {
            grant: &envelope.grant,
            arrival: Arrival::Console,
            peer: None,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Token(scope) => Caller::Console {
            token_id: &scope.token_id,
            scopes: &scope.scopes,
            allow_destructive: scope.allow_destructive,
            arrival: Arrival::Console,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Principal(principal) => Caller::Principal {
            principal,
            arrival: Arrival::Console,
            trace: frame.trace.as_deref(),
        },
    };
    let Some(mcp) = frame.mcp.as_ref() else {
        eprintln!("summrise-device: a frame carried neither a request nor a subscription");
        return None;
    };
    let (response, journal_seq) = server.handle_acknowledged(mcp, caller).await;
    // **ONE WIRE TYPE, TWO SIDES.** The answer is `summrise_protocol::Answer`, the type the console
    // parses: the outcome half's journal `seq` rides the frame, never the JSON-RPC body an MCP
    // client sees. It is absent when this process keeps no journal or the call never finished.
    let body = if response.get("error").is_some() {
        summrise_protocol::Body::Error { error: response }
    } else {
        summrise_protocol::Body::Result { result: response }
    };
    let answer = summrise_protocol::Answer {
        id: frame.id,
        journal_seq,
        body,
    };
    serde_json::to_value(answer).ok()
}
