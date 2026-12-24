//! Member-authorized Activity fanout and its older-page cursor.
//!
//! Kept apart from the call routing in `caller.rs`: Activity reads only group-scope audit rows
//! from this device and every other reachable canonical member, then merges them per call.
//! Request-driven only; there is no polling loop.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::task::JoinSet;

use super::audit::{merge_rows, GroupAuditRow, MAX_ACTIVITY_ROWS};
use super::caller::{FANOUT_OVERALL, FANOUT_PER_PEER};
use super::{DirectBackend, DirectError};

/// Member-authorized Activity fanout: read this device's group rows and each other canonical
/// member's over `audit.read`, in parallel with bounded waits (5 s overall, 1.5 s per peer,
/// ≤200 rows/peer/page). Peer rows are strictly validated (group scope, this group, bounded
/// fields, concerns the returning peer) before merging by `(trace, caller, target)` (target
/// authoritative within the pair); label unreachable members and return `partial` when any
/// observation failed. Request-driven only; never a 1 Hz loop.
#[allow(dead_code)] // retained for tests and callers that read only the newest page
pub async fn activity_audit(
    backend: Arc<dyn DirectBackend>,
    limit: usize,
) -> Result<Value, DirectError> {
    activity_audit_page(backend, limit, None).await
}

/// Like [`activity_audit`], one page older: `before_ms` returns only rows strictly older than
/// that millisecond timestamp. `None` reads the newest page. The response window carries
/// `oldest_ms` and `has_more` so the page can walk backwards without repeating a row.
pub async fn activity_audit_page(
    backend: Arc<dyn DirectBackend>,
    limit: usize,
    before_ms: Option<u64>,
) -> Result<Value, DirectError> {
    let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
    let Some(view) = backend.view().await else {
        return Err(DirectError::retry(
            "group_unavailable",
            "this device has no canonical group state for Activity",
            1_000,
        ));
    };
    let self_id = view.this_device_id.clone();
    if !view.is_member(&self_id) {
        return Err(DirectError::new(
            "not_a_member",
            "this machine is not a current member of the group",
        ));
    }
    let started = Instant::now();
    let (local_rows, local_more) = backend.audit().read_page_before(limit, before_ms).await;
    let local_count = local_rows.len();
    let mut any_member_more = local_more;
    let mut all_rows: Vec<GroupAuditRow> = local_rows;

    let peers: Vec<String> = view
        .snapshot
        .members
        .iter()
        .filter(|id| **id != self_id)
        .cloned()
        .collect();
    let mut results: std::collections::HashMap<String, Result<Value, DirectError>> =
        std::collections::HashMap::new();
    let mut set: JoinSet<(String, Result<Value, DirectError>)> = JoinSet::new();
    for (index, peer) in peers.iter().enumerate() {
        let backend = Arc::clone(&backend);
        let peer = peer.clone();
        let group_id = view.group_id.clone();
        // Small deterministic spread so 16 peers do not dial in lockstep (no timer, no 1 Hz).
        let jitter = (index as u64) * 37 % 75;
        set.spawn(async move {
            // Omit the cursor on the newest page: a 2.2.11 peer's `audit.read` refuses an
            // unknown `before_ms` field, so sending it as null breaks the first Activity page
            // during a rolling upgrade. A cursor page still carries the timestamp.
            let mut params = json!({
                "group_id": group_id,
                "limit": limit,
            });
            if let Some(before_ms) = before_ms {
                params["before_ms"] = json!(before_ms);
            }
            let call = async {
                tokio::time::sleep(Duration::from_millis(jitter)).await;
                backend
                    .call_peer(&peer, "audit.read", params, FANOUT_PER_PEER)
                    .await
            };
            let outcome =
                match tokio::time::timeout(FANOUT_PER_PEER + Duration::from_millis(jitter), call)
                    .await
                {
                    Ok(result) => result,
                    Err(_) => Err(DirectError::transport(
                        "timeout",
                        "the peer did not answer the Activity read in time",
                        None,
                    )),
                };
            (peer, outcome)
        });
    }
    let deadline = tokio::time::Instant::now() + FANOUT_OVERALL;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            set.abort_all();
            break;
        }
        match tokio::time::timeout(deadline - now, set.join_next()).await {
            Ok(Some(Ok((peer, result)))) => {
                results.insert(peer, result);
            }
            Ok(Some(Err(_))) => {
                // A task panicked; continue collecting the rest and mark the others below.
            }
            Ok(None) => break,
            Err(_) => {
                set.abort_all();
                break;
            }
        }
    }

    let observed_ms = backend.now_ms();
    let mut members = vec![json!({
        "id": self_id,
        "name": view.member_name(&self_id),
        "reachable": true,
        "rows": local_count,
        "has_more": local_more,
        "observed_ms": observed_ms,
        "error": null,
    })];
    let mut unreachable: Vec<Value> = Vec::new();
    let mut partial = false;
    for peer in &peers {
        let peer_observed = backend.now_ms();
        match results.get(peer) {
            Some(Ok(result)) => {
                let rows = result
                    .get("rows")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                serde_json::from_value::<GroupAuditRow>(row.clone()).ok()
                            })
                            .filter(|row| row.validate_peer_row(peer, &view.group_id))
                            .take(limit)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let count = rows.len();
                let peer_more = result
                    .get("has_more")
                    .and_then(Value::as_bool)
                    .unwrap_or(count >= limit);
                any_member_more |= peer_more;
                all_rows.extend(rows);
                members.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "reachable": true,
                    "rows": count,
                    "has_more": peer_more,
                    "observed_ms": peer_observed,
                    "error": null,
                }));
            }
            other => {
                partial = true;
                let error = match other {
                    Some(Err(error)) => error.code.clone(),
                    Some(Ok(_)) => "invalid_response".to_owned(),
                    None => "timeout".to_owned(),
                };
                let error = if error == "target_unreachable" {
                    "unreachable".to_owned()
                } else {
                    error
                };
                members.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "reachable": false,
                    "rows": 0,
                    "has_more": false,
                    "observed_ms": peer_observed,
                    "error": error,
                }));
                unreachable.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "error": error,
                }));
            }
        }
    }
    // More rows exist when a member still has an older page, or when the fetched rows span more
    // distinct calls than one page holds (the merge truncates them). Caller/target pairs for the
    // same call count once; simply comparing raw row counts would over-report at the page edge.
    let unique_calls = all_rows
        .iter()
        .enumerate()
        .map(|(index, row)| row.join_key(index))
        .collect::<std::collections::HashSet<_>>()
        .len();
    let merged = merge_rows(all_rows, limit);
    let returned = merged.len();
    let oldest_ms = merged.last().map(|row| row.ts_ms);
    let has_more = any_member_more || unique_calls > limit;
    let lines = serde_json::to_value(&merged).unwrap_or_else(|_| json!([]));
    let _ = started;
    Ok(json!({
        "lines": lines,
        "window": {
            "limit": limit,
            "returned": returned,
            "before_ms": before_ms,
            "oldest_ms": oldest_ms,
            "has_more": has_more,
        },
        "partial": partial,
        "observed_ms": observed_ms,
        "members": members,
        "unreachable": unreachable,
        "note": "group rows from reachable machines only",
    }))
}
