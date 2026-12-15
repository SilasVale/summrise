//! Subscription follows on the console channel: event-journal and terminal-stream pushes.
//!
//! Extracted from `console.rs` (the serve-loop split's first cut): these are the two long-lived
//! reads a channel can hold beside one-shot calls. Both park until unsubscribed, both register
//! their stop sender in the one streams map the serve loop owns, and both write through the same
//! [`Outbound`] queue — a follow's push is released by the socket writer, never by its own task,
//! which is the one-frame window that bounds a lagging console. The serve loop keeps the socket,
//! the dispatch arms that spawn these tasks, and the unsubscribe arm that drops their senders.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};

use super::{ConsoleEndpoint, Outbound};
use crate::mcp::{Arrival, Caller, DeviceServer};
use crate::remote;

/// How often a follow waiting for its frame to be written checks whether the console has fallen
/// out of the ring's window.
///
/// The wait is a loop of these checks rather than an unbounded await: a console that stopped
/// reading is turned into the one sentence its paged catch-up can recover from, instead of a task
/// parked for as long as the socket stays open.
const FOLLOW_GAP_CHECK: Duration = Duration::from_millis(250);

/// How many terminal subscriptions one channel may hold at once.
///
/// A subscription is a read parked on this device's ring for as long as a page is open, so the cap
/// is a page-lifetime bound rather than a per-request one; sixteen is more terminals than one
/// operator watches and far under the console's own stream cap.
pub(super) const MAX_SUBSCRIPTIONS: usize = 16;

/// How long one follow read parks before the loop looks at its stop signal again.
const FOLLOW_WAIT: Duration = Duration::from_secs(2);

/// The most output one pushed frame carries.
///
/// The console hands the page a frame at a time anyway; keeping a frame small keeps the WebSocket
/// (and a relay in front of it) from carrying a megabyte burst as one message.
pub(super) const FOLLOW_CHUNK: usize = 32 * 1024;

/// Lock the subscription map, treating a poisoned lock as the map (a panic elsewhere must not take
/// the channel down with it).
pub(super) fn lock_streams(
    streams: &Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>,
) -> std::sync::MutexGuard<'_, HashMap<u64, tokio::sync::oneshot::Sender<()>>> {
    streams
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Follow the device's event journal from a sequence, pushing one frame per event until stopped.
pub(super) fn spawn_events(
    frame: remote::RemoteFrame,
    bus: Option<Arc<summrise_bus::Bus>>,
    outgoing: tokio::sync::mpsc::Sender<Outbound>,
    streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>>,
) {
    tokio::spawn(async move {
        let id = frame.id;
        let from_seq = frame.events.map(|events| events.from_seq).unwrap_or(0);
        let Some(bus) = bus else {
            let _ = outgoing
                .send(Outbound::Answer(json!({
                    "id": id,
                    "error": {
                        "code": -32000,
                        "message": "this device has no event journal",
                    },
                })))
                .await;
            return;
        };
        // A cursor older than the retained window is told what retention took before any retained
        // row arrives. The reset is a frame of its own, not an event: it has no journal sequence and
        // must not be mistaken for one.
        let reset = bus.reset(from_seq);
        if let Some(reset) = &reset {
            let pushed = json!({
                "evt": {
                    "sub": id,
                    "reset": {
                        "snapshot_seq": reset.snapshot_seq,
                        "lost": { "from": reset.lost_from, "to": reset.lost_to },
                    },
                },
            });
            if outgoing.send(Outbound::Answer(pushed)).await.is_err() {
                return;
            }
        }
        // After a reset the subscriber starts at the oldest retained row, so the rows that survived
        // still arrive; without one it starts exactly at the cursor the console named.
        let subscribe_from = if reset.is_some() {
            bus.oldest_seq()
        } else {
            from_seq
        };
        let mut subscription = match bus.subscribe(subscribe_from) {
            Ok(subscription) => subscription,
            Err(error) => {
                let _ = outgoing
                    .send(Outbound::Answer(json!({
                        "id": id,
                        "error": { "code": -32000, "message": error.to_string() },
                    })))
                    .await;
                return;
            }
        };
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        lock_streams(&streams).insert(id, stop);
        loop {
            let next = tokio::select! {
                _ = &mut stopped => break,
                next = subscription.next() => next,
            };
            let Some(event) = next else {
                break;
            };
            let pushed = json!({ "id": id, "evt": { "sub": id, "event": event } });
            if outgoing.send(Outbound::Answer(pushed)).await.is_err() {
                break;
            }
        }
        lock_streams(&streams).remove(&id);
    });
}

/// Follow one terminal session for a subscription: one audited read for the ack, then pushed frames.
///
/// **THE ONE AUDITED CALL IS THE SUBSCRIBE.** The frame carries a `terminal.read`, and this runs it
/// exactly as a poll would — same admission, same `server.handle`, same audit line — then keeps
/// reading the ring on the session's own notifier for as long as the console holds the subscription.
/// A frame per chunk would otherwise be a tool call (and two audit lines) per chunk.
pub(super) fn spawn_follow(
    frame: remote::RemoteFrame,
    endpoint: ConsoleEndpoint,
    server: DeviceServer,
    key: Option<VerifyingKey>,
    outgoing: tokio::sync::mpsc::Sender<Outbound>,
    streams: Arc<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<()>>>>,
) {
    tokio::spawn(async move {
        let id = frame.id;
        let Some(subscribe) = frame.subscribe.clone() else {
            return;
        };
        let request_id = frame
            .mcp
            .as_ref()
            .and_then(|mcp| mcp.get("id"))
            .cloned()
            .unwrap_or(Value::Null);
        let target = format!("mcp:{}", endpoint.device_id);
        let principal = remote::PrincipalDoor::new(&target, server.principal_replay(), key);
        let admitted = match remote::admit_with_principal(
            &frame,
            &endpoint.device_id,
            key.as_ref(),
            crate::http::now_ms(),
            remote::Transport::Console,
            server.nonces(),
            server.c1_verify().then_some(&principal),
        ) {
            Ok(admitted) => admitted,
            Err(refusal) => {
                server
                    .audit_refused("terminal.read", refusal.detail(), Arrival::Console, None)
                    .await;
                let error = json!({
                    "id": id,
                    "error": remote::jsonrpc_error(
                        request_id,
                        remote::GRANT_REFUSAL_CODE,
                        refusal.message(),
                    ),
                });
                let _ = outgoing.send(Outbound::Answer(error)).await;
                return;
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
            // A control-only fact carries no call and is not a subscription (D3).
            remote::Admitted::Control => return,
        };
        // The ack is the first read: it carries the retained output from the cursor the console
        // named, and it is the one audited call this subscription makes.
        let Some(mcp) = frame.mcp.as_ref() else {
            let _ = outgoing
                .send(Outbound::Answer(
                    json!({ "term": { "sub": id, "error": "the subscription carried no request" } }),
                ))
                .await;
            return;
        };
        let response = server.handle(mcp, caller).await;
        let first = if response.get("error").is_some() {
            json!({ "id": id, "error": response })
        } else {
            json!({ "id": id, "result": response })
        };
        if outgoing.send(Outbound::Answer(first)).await.is_err() {
            return;
        }
        let mut cursor = read_cursor(&response).unwrap_or(subscribe.from);
        let terminal = server.terminal_registry();
        let Some(session) = crate::capabilities::terminal::SessionId::parse(&subscribe.session_id)
        else {
            let _ = outgoing
                .send(Outbound::Answer(json!({
                    "term": { "sub": id, "error": "the id is not a session id" }
                })))
                .await;
            return;
        };
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        lock_streams(&streams).insert(id, stop);
        loop {
            let answer = tokio::select! {
                _ = &mut stopped => break,
                answer = terminal.read_wait(&session, cursor, FOLLOW_WAIT) => answer,
            };
            match answer {
                Ok(answer) => {
                    if !answer.data.is_empty() {
                        let mut offset = 0usize;
                        for chunk in utf8_chunks(&answer.data, FOLLOW_CHUNK) {
                            // Each frame ends at the bytes it carries, so a reconnect after this
                            // chunk replays the rest of the read. The lag check uses its start.
                            let from = cursor + offset as u64;
                            offset += chunk.len();
                            let pushed = json!({
                                "term": {
                                    "sub": id,
                                    "session": subscribe.session_id,
                                    "data": String::from_utf8_lossy(chunk),
                                    "cursor": cursor + offset as u64,
                                    "alive": answer.alive,
                                }
                            });
                            match push_follow_frame(
                                &outgoing,
                                &terminal,
                                &session,
                                pushed,
                                from,
                                &mut stopped,
                            )
                            .await
                            {
                                FollowPush::Written => {}
                                FollowPush::Cut(sentence) => {
                                    let _ = outgoing
                                        .send(Outbound::Answer(
                                            json!({ "term": { "sub": id, "error": sentence } }),
                                        ))
                                        .await;
                                    lock_streams(&streams).remove(&id);
                                    return;
                                }
                                FollowPush::Stopped | FollowPush::Gone => {
                                    lock_streams(&streams).remove(&id);
                                    return;
                                }
                            }
                        }
                    }
                    cursor = answer.cursor;
                    if !answer.alive {
                        let _ = outgoing
                            .send(Outbound::Answer(json!({
                                "term": {
                                    "sub": id,
                                    "alive": false,
                                    "cursor": cursor,
                                    "exit_code": answer.end.exit_code,
                                    "signal": answer.end.signal,
                                }
                            })))
                            .await;
                        break;
                    }
                }
                Err(error) => {
                    let _ = outgoing
                        .send(Outbound::Answer(
                            json!({ "term": { "sub": id, "error": error.to_string() } }),
                        ))
                        .await;
                    break;
                }
            }
        }
        lock_streams(&streams).remove(&id);
    });
}

/// What waiting for one followed frame's write decided.
enum FollowPush {
    /// The socket writer took the frame.
    Written,
    /// The subscription was stopped while the frame waited.
    Stopped,
    /// The socket writer is gone; the channel is closing.
    Gone,
    /// The console fell out of the ring's window: this sentence stops the subscription.
    Cut(String),
}

/// Hand one followed frame to the socket writer and wait for it to be written.
///
/// **THIS WAIT IS THE LAG BOUND.** A follow may have one frame in the outbound queue at a time, so
/// a console that stops reading cannot make the follow stack output in front of another call's
/// answer. While the frame waits, the ring is checked every [`FOLLOW_GAP_CHECK`]: when the console
/// is so far behind that the ring has dropped the bytes this frame starts at, the subscription is
/// cut with the ring's own refusal — the sentence the console's paged catch-up already parses to
/// resume from the oldest byte the device still has. A merely slow console is waited for, because
/// the frame's queue is bounded and no output is lost.
async fn push_follow_frame(
    outgoing: &tokio::sync::mpsc::Sender<Outbound>,
    terminal: &crate::capabilities::terminal::PtyRegistry,
    session: &crate::capabilities::terminal::SessionId,
    value: Value,
    from: u64,
    stopped: &mut tokio::sync::oneshot::Receiver<()>,
) -> FollowPush {
    let (written, mut acknowledged) = tokio::sync::oneshot::channel::<()>();
    if outgoing
        .send(Outbound::Push { value, written })
        .await
        .is_err()
    {
        return FollowPush::Gone;
    }
    loop {
        tokio::select! {
            _ = &mut *stopped => return FollowPush::Stopped,
            acknowledged = &mut acknowledged => {
                return match acknowledged {
                    Ok(()) => FollowPush::Written,
                    Err(_) => FollowPush::Gone,
                };
            }
            _ = tokio::time::sleep(FOLLOW_GAP_CHECK) => {
                // Reading one byte at this cursor is the cheapest question the ring answers with
                // its window: `Ok` means the frame is still inside it, `CursorTooOld` names the
                // oldest byte the console can page from.
                if let Err(error) = terminal.read_with_limit(session, from, Some(1)) {
                    return FollowPush::Cut(error.to_string());
                }
            }
        }
    }
}

/// The cursor a read answer ended at, from the MCP envelope `server.handle` returns.
fn read_cursor(response: &Value) -> Option<u64> {
    let text = response
        .get("result")?
        .get("content")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?;
    let answer: Value = serde_json::from_str(text).ok()?;
    answer.get("cursor").and_then(Value::as_u64)
}

/// Split bytes into frames without cutting a UTF-8 sequence in half.
pub(super) fn utf8_chunks(bytes: &[u8], max: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + max).min(bytes.len());
        if end < bytes.len() {
            // A continuation byte at the cut means the sequence started before it: back up to the
            // lead byte so one frame never ends mid-character.
            while end > start && (bytes[end] & 0xC0) == 0x80 {
                end -= 1;
            }
            if end == start {
                end = (start + max).min(bytes.len());
            }
        }
        out.push(&bytes[start..end]);
        start = end;
    }
    out
}
