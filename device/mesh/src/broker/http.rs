//! The broker's HTTP surface: the routes that publish, look up and hand out notes.
//!
//! Every handler answers with [`ApiError`] or a JSON body; the bodies carry no
//! frames, only addresses and signed notes. [`super::Broker::router`] mounts
//! them over the in-memory table and inbox.

use std::collections::HashMap;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::keys;
use crate::rendezvous::{
    poll_message, ConnectRequest, LookupResponse, Registration, RendezvousError, RequestsResponse,
    POLL_SKEW_MS,
};

use super::{Broker, Entry, QueuedRequest, MAX_REGISTRATION_TTL_MS, MAX_REQUEST_TTL_MS};

/// The shape of every error this API returns, matching the device API's body.
#[derive(Debug, Serialize)]
pub(super) struct ErrorBody {
    error: &'static str,
    detail: String,
}

pub(super) type ApiError = (StatusCode, Json<ErrorBody>);

fn api_error(status: StatusCode, error: &'static str, detail: impl Into<String>) -> ApiError {
    (
        status,
        Json(ErrorBody {
            error,
            detail: detail.into(),
        }),
    )
}

fn not_found(detail: impl Into<String>) -> ApiError {
    api_error(StatusCode::NOT_FOUND, "unknown_peer", detail)
}

fn table_full(limit: usize) -> ApiError {
    api_error(
        StatusCode::TOO_MANY_REQUESTS,
        "table_full",
        format!("the broker already holds its maximum of {limit} registrations"),
    )
}

/// Whether `peer_id` is exactly one lowercase-hex Ed25519 public key.
///
/// The broker indexes by the string, so this is what makes the key canonical:
/// a case or whitespace variant is refused at the door instead of becoming a
/// second, unreachable entry for the same key. 64 characters is the hex
/// spelling of 32 bytes.
fn is_canonical_peer_id(peer_id: &str) -> bool {
    peer_id.len() == 64
        && peer_id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn malformed_peer_id(peer_id: &str) -> ApiError {
    api_error(
        StatusCode::BAD_REQUEST,
        "malformed_peer_id",
        format!("{peer_id:?} is not a peer id; it must be exactly 64 lowercase hex characters"),
    )
}

fn poisoned_table() -> ApiError {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "broker_state",
        "the broker's registration table is poisoned",
    )
}

fn poisoned_inbox() -> ApiError {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "broker_state",
        "the broker's connect-request inbox is poisoned",
    )
}

/// `GET /health` - liveness only.
///
/// It names the service and nothing else: no peer id, no registration count, no version of
/// the table. The proof that it cannot leak is `the_broker_health_route_never_names_a_peer_or_a_count`.
pub(super) async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "v": 1, "service": "summrise-broker", "status": "ok" }))
}

/// `POST /register` — verify one registration and upsert it by peer id.
pub(super) async fn register(
    State(broker): State<Broker>,
    body: Result<Json<Registration>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(registration) = body.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_body",
            rejection.body_text(),
        )
    })?;
    if !is_canonical_peer_id(&registration.peer_id) {
        return Err(malformed_peer_id(&registration.peer_id));
    }
    registration.verify_self().map_err(|error| match error {
        RendezvousError::BadSignature => api_error(
            StatusCode::FORBIDDEN,
            "bad_signature",
            "the registration's signature does not verify",
        ),
        other => api_error(
            StatusCode::BAD_REQUEST,
            "malformed_registration",
            other.to_string(),
        ),
    })?;

    // THE PEER CHOOSES ITS TTL IN THE SIGNED BYTES, so the broker is the one that must refuse an
    // unreasonable one: a `u64::MAX` would hold a slot against every other peer for ever.
    if registration.ttl_ms > MAX_REGISTRATION_TTL_MS {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "ttl_too_long",
            format!(
                "ttl_ms {} exceeds the broker's maximum of {MAX_REGISTRATION_TTL_MS} ms",
                registration.ttl_ms
            ),
        ));
    }

    let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
    // FRESHNESS IS THE BROKER'S. This used to sweep with the registering peer's own stamp, so a peer
    // whose clock was in the future evicted live entries; the receipt time removes the peer from the
    // question entirely.
    let now_ms = broker.now();
    table.retain(|_, entry| !entry.is_stale(now_ms));
    if !table.contains_key(&registration.peer_id) && table.len() >= broker.max_registrations {
        return Err(table_full(broker.max_registrations));
    }
    table.insert(
        registration.peer_id.clone(),
        Entry {
            registration,
            received_at_ms: now_ms,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

/// The clock the caller supplies. **IT IS REQUIRED BY THE WIRE AND IGNORED BY THE BROKER** — the name
/// keeps the parameter in the URL, and the leading underscore says the value is deliberately unused;
/// freshness comes from the broker's own clock (see the module docs).
#[derive(Debug, Deserialize)]
pub(super) struct ClockQuery {
    #[serde(rename = "now_ms")]
    _now_ms: u64,
}

/// What a poll must carry: the timestamp it signed, and that signature.
#[derive(Debug, Deserialize)]
pub(super) struct PollQuery {
    #[serde(rename = "now_ms")]
    now_ms: u64,
    sig: String,
}

/// `GET /lookup/:peer_id?now_ms=…` — the fresh candidates and their stamp.
pub(super) async fn lookup(
    State(broker): State<Broker>,
    Path(peer_id): Path<String>,
    query: Result<Query<ClockQuery>, QueryRejection>,
) -> Result<Json<LookupResponse>, ApiError> {
    let Query(_query) = query.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_query",
            rejection.body_text(),
        )
    })?;

    if !is_canonical_peer_id(&peer_id) {
        return Err(malformed_peer_id(&peer_id));
    }
    let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
    // A lookup is where a stale entry would otherwise be hidden forever. The sweep uses the broker's
    // clock; the caller's `now_ms` cannot make another peer's registration disappear.
    table.retain(|_, entry| !entry.is_stale(broker.now()));
    let Some(entry) = table.get(&peer_id) else {
        return Err(not_found(format!("no registration for {peer_id}")));
    };
    Ok(Json(LookupResponse {
        issued_at_ms: entry.registration.issued_at_ms,
        candidates: entry.registration.candidates.clone(),
    }))
}

/// Drop expired notes, and empty queues, for EVERY target under the inbox lock.
///
/// The caps count what is stored; an expired note is not something a target can ever take, so it must
/// not hold a slot. Without this sweep a target that never polls again (or an attacker who filled
/// many queues and stopped) keeps the inbox full until the broker restarts: registration is cheap, so
/// that is a mesh-wide `429` for the cost of 4096 signed notes.
fn sweep_inbox(inbox: &mut HashMap<String, Vec<QueuedRequest>>, now_ms: u64) {
    inbox.retain(|_, queue| {
        queue.retain(|queued| !queued.is_expired(now_ms));
        !queue.is_empty()
    });
}

/// `POST /request/:target` — verify a connect request and leave it for its
/// target.
///
/// A request that names a target which never registered is a 404: there is no
/// serving session to hand it to, and the requester should treat the peer as
/// absent. The body's `target_id` must agree with the path, so one note cannot
/// be addressed to two peers.
pub(super) async fn leave_request(
    State(broker): State<Broker>,
    Path(target): Path<String>,
    body: Result<Json<ConnectRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(request) = body.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_body",
            rejection.body_text(),
        )
    })?;
    if !is_canonical_peer_id(&target) {
        return Err(malformed_peer_id(&target));
    }
    request.verify_self().map_err(|error| match error {
        RendezvousError::BadSignature => api_error(
            StatusCode::FORBIDDEN,
            "bad_signature",
            "the connect request's signature does not verify",
        ),
        other => api_error(
            StatusCode::BAD_REQUEST,
            "malformed_request",
            other.to_string(),
        ),
    })?;
    if request.target_id != target {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "malformed_request",
            "the connect request's target_id does not match the path",
        ));
    }

    let now_ms = broker.now();
    {
        let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
        table.retain(|_, entry| !entry.is_stale(now_ms));
        if !table.contains_key(&target) {
            return Err(not_found(format!(
                "no registration for {target}; a peer that never registered is not awaiting a connect"
            )));
        }
    }

    // A SIGNED TTL IS NOT A PERMISSION. The same ceiling a registration gets: without it a request
    // signed with `u64::MAX` waits in the inbox for ever, and the target's next poll takes a note about a
    // rendezvous that cannot happen.
    if request.ttl_ms > MAX_REQUEST_TTL_MS {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "ttl_too_long",
            format!(
                "ttl_ms {} exceeds the broker's maximum of {MAX_REQUEST_TTL_MS} ms",
                request.ttl_ms
            ),
        ));
    }

    let mut inbox = broker.inbox.lock().map_err(|_| poisoned_inbox())?;
    // EXPIRED NOTES DO NOT HOLD SLOTS, in any queue: sweep every target, not just this one.
    sweep_inbox(&mut inbox, now_ms);
    // THE QUEUE IS BOUNDED BOTH WAYS. A per-target cap stops one target being buried; a total cap stops
    // an attacker who registered many targets from multiplying that per-target allowance into unbounded
    // memory. The counts are computed under the lock, so two simultaneous senders cannot both fit.
    let queued: usize = inbox.values().map(Vec::len).sum();
    let for_target = inbox.get(&target).map(Vec::len).unwrap_or(0);
    if for_target >= broker.max_requests_per_target {
        return Err(api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "inbox_full",
            format!(
                "{target} already has {} waiting connect requests (its maximum); the queue is taken whole on the next poll",
                broker.max_requests_per_target
            ),
        ));
    }
    if queued >= broker.max_queued_requests {
        return Err(api_error(
            StatusCode::TOO_MANY_REQUESTS,
            "inbox_full",
            format!(
                "the broker already holds {} waiting connect requests (its maximum across every target)",
                broker.max_queued_requests
            ),
        ));
    }
    inbox.entry(target).or_default().push(QueuedRequest {
        request,
        received_at_ms: now_ms,
    });
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /requests/:target?now_ms=…` — hand the target its pending requests
/// once.
///
/// The queue is removed before it is filtered and answered, so two pollers
/// cannot both see the same note. Requests past their ttl are dropped rather
/// than returned; a registered peer with nothing waiting gets an empty list,
/// which is not an error.
pub(super) async fn take_requests(
    State(broker): State<Broker>,
    Path(target): Path<String>,
    query: Result<Query<PollQuery>, QueryRejection>,
) -> Result<Json<RequestsResponse>, ApiError> {
    let Query(poll) = query.map_err(|rejection| {
        api_error(
            StatusCode::BAD_REQUEST,
            "malformed_query",
            rejection.body_text(),
        )
    })?;

    if !is_canonical_peer_id(&target) {
        return Err(malformed_peer_id(&target));
    }
    // **AN INBOX IS THE PEER'S OWN, AND A PUBLIC KEY IS NOT A CREDENTIAL.** The queue is drained by
    // whoever polls it, so without this check any client that can reach the broker could read another
    // peer's signed connect requests — and stop the relay fallback it was about to use — by naming
    // its key. The poll carries the target's signature, which only the target can produce.
    let now_ms = broker.now();
    // **SWEEP BEFORE THE 404.** A target whose registration lapsed can never poll again, so returning
    // early would leave its expired notes counting against the caps for the rest of their ttl. The
    // inbox lock is taken first; no path holds it and the table lock together, so the order is safe.
    let mut inbox = broker.inbox.lock().map_err(|_| poisoned_inbox())?;
    sweep_inbox(&mut inbox, now_ms);
    {
        let mut table = broker.table.lock().map_err(|_| poisoned_table())?;
        table.retain(|_, entry| !entry.is_stale(now_ms));
        if !table.contains_key(&target) {
            return Err(not_found(format!("no registration for {target}")));
        }
    }

    // The inbox is the peer's own; the check is here, after the 404, so an unknown id still answers
    // the same thing the public lookup does, and before the remove, so a stranger drains nothing.
    verify_poll(&target, &poll, now_ms)?;
    let waiting = inbox.remove(&target).unwrap_or_default();
    let requests = waiting
        .into_iter()
        .filter(|queued| !queued.is_expired(now_ms))
        .map(|queued| queued.request)
        .collect();
    Ok(Json(RequestsResponse { requests }))
}

/// Check a poll's signature and timestamp against the broker's own clock.
fn verify_poll(target: &str, poll: &PollQuery, broker_now_ms: u64) -> Result<(), ApiError> {
    let public = keys::hex_decode(target)
        .ok()
        .and_then(|bytes| <[u8; keys::PUBLIC_KEY_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| malformed_peer_id(target))?;
    let signature = keys::hex_decode(&poll.sig)
        .ok()
        .and_then(|bytes| <[u8; keys::SIGNATURE_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| unauthorized("the poll's signature is not hex Ed25519"))?;
    if poll.now_ms.abs_diff(broker_now_ms) > POLL_SKEW_MS {
        return Err(unauthorized(
            "the poll's timestamp is outside the clock window; sign a fresh one",
        ));
    }
    keys::verify(&public, &poll_message(target, poll.now_ms), &signature)
        .map_err(|_| unauthorized("the poll is not signed by the peer it names"))
}

fn unauthorized(detail: &str) -> ApiError {
    api_error(StatusCode::UNAUTHORIZED, "unauthorized", detail)
}
