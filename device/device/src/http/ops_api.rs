//! The Ops workspace's JSON page: the wire shapes and the one serializer.
//!
//! [`ops_wire_json`] renders an activity page for `/ops/frame` and `/ops/frames`, keeping the
//! pre-M0 field order byte for byte; [`OpsWirePage`] and [`OpsWireRow`] are its shapes. The router
//! in [`crate::http`] mounts the routes and the activity module builds the page.

use super::*;

/// The wire page mirrors `ActivityPage`'s declaration order exactly, so the `off` answer is the
/// same byte string the route produced before M0 — not merely the same JSON with sorted keys.
#[derive(Serialize)]
pub(super) struct OpsWirePage<'a> {
    rows: Vec<OpsWireRow<'a>>,
    next: u64,
    more: bool,
    counts: &'a activity::GroupCounts,
}

/// The pre-M0 row, followed by T1's four optional keys. `off` supplies `None` for all four, so
/// `skip_serializing_if` removes them and the preceding 22 fields serialize in their old order.
#[derive(Serialize)]
pub(super) struct OpsWireRow<'a> {
    id: u64,
    seq: u64,
    end_seq: Option<u64>,
    at_ms: u64,
    time: &'a str,
    started: &'a str,
    duration_ms: u64,
    running: bool,
    tool: &'a str,
    verb: &'a str,
    group: &'a str,
    decision: &'a str,
    status: &'a str,
    failed: bool,
    caller: &'a str,
    args: &'a str,
    outcome: &'a str,
    error: &'a str,
    run_id: &'a str,
    session: &'a str,
    turn: bool,
    turn_label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a activity::ActivityRowActor>,
}

/// Project one bounded activity page onto the wire. Only the four optional keys differ between
/// the two stages; every other field keeps its name, order, and value.
pub(super) fn ops_wire_json(page: &activity::ActivityPage, ops_stream: bool) -> String {
    let wire = OpsWirePage {
        rows: page
            .rows
            .iter()
            .map(|row| OpsWireRow {
                id: row.id,
                seq: row.seq,
                end_seq: row.end_seq,
                at_ms: row.at_ms,
                time: &row.time,
                started: &row.started,
                duration_ms: row.duration_ms,
                running: row.running,
                tool: &row.tool,
                verb: &row.verb,
                group: &row.group,
                decision: &row.decision,
                status: &row.status,
                failed: row.failed,
                caller: &row.caller,
                args: &row.args,
                outcome: &row.outcome,
                error: &row.error,
                run_id: &row.run_id,
                session: &row.session,
                turn: row.turn,
                turn_label: &row.turn_label,
                run: if ops_stream { row.run.as_deref() } else { None },
                call: if ops_stream {
                    row.call.as_deref()
                } else {
                    None
                },
                txn: if ops_stream { row.txn.as_deref() } else { None },
                actor: if ops_stream { row.actor.as_ref() } else { None },
            })
            .collect(),
        next: page.next,
        more: page.more,
        counts: &page.counts,
    };
    serde_json::to_string(&wire).expect("an activity page serializes")
}
