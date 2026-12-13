//! The panel's transaction facts: one projection of the registry plus the bounded audit tail.
//!
//! [`txn_facts`] joins a working registry record with what the retained audit rows still say about
//! it, so a transaction whose `txn.begin` row has rotated out is still listed as retained. The
//! router mounts the handlers that read it; the tail reader and its [`crate::http::reads::AuditTail`]
//! stay in [`crate::http`] because activity and journal reads use them too.

use super::*;

/// The door a row names, as a person reads it: the author of a claim the tail still carries.
fn row_author(line: &serde_json::Value) -> String {
    let transport = line
        .get("transport")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let token = line.get("token_id").and_then(serde_json::Value::as_str);
    match transport {
        "loopback" => "the install door".to_owned(),
        "panel" => "the panel".to_owned(),
        "console" => match token {
            Some("operator") => "the console operator".to_owned(),
            Some(id) => format!("token {id}"),
            None => "the console".to_owned(),
        },
        "mesh" => "a mesh peer".to_owned(),
        _ => "not recorded".to_owned(),
    }
}

/// Every working transaction and every transaction the audit names, with the receipt this process
/// still holds. Working ids are seeded from the registry so a rotated-out `txn.begin` cannot hide a
/// recovery target.
///
/// A transaction's group is its row's `txn` field. When the registry has the record, its counters
/// are the device's totals and `retained` is true. When it does not (a restart, or eviction past the
/// retention window), the group survives from the audit with `retained: false`: its counters and its
/// declared ending lived in the receipt and are not invented, but the claim the transaction's own
/// `txn.begin` row still carries in this tail — the purpose and the door — is reported. When that
/// begin row is outside the bounded tail, the purpose falls back to "(purpose not retained)".
pub(super) fn txn_facts(
    app: &AppState,
    audit: Option<&[serde_json::Value]>,
    now_ms: u64,
) -> Vec<panel::TxnFact> {
    use std::collections::HashMap;

    let lines = audit.unwrap_or(&[]);
    let mut ids: Vec<String> = Vec::new();
    // The live registry is authoritative for working records. Their declaration row may have
    // rotated out of the bounded audit tail, but the operator must still be able to see and end them.
    for txn in app.txns.working() {
        let id = txn.id().as_str().to_owned();
        if !ids.iter().any(|seen| seen == &id) {
            ids.push(id);
        }
    }
    // The declaration's own row, by the call id its ending shares: the purpose and the author of a
    // registry-less transaction are still in the tail when that row is.
    let mut claim_by_call: HashMap<u64, (String, String)> = HashMap::new();
    for line in lines {
        if let Some(txn) = line
            .get("txn")
            .and_then(serde_json::Value::as_str)
            .filter(|txn| !txn.is_empty())
        {
            if !ids.iter().any(|seen| seen == txn) {
                ids.push(txn.to_owned());
            }
        }
        let is_begin = line.get("event").and_then(serde_json::Value::as_str) == Some("begin");
        let is_txn_begin =
            line.get("tool").and_then(serde_json::Value::as_str) == Some("txn.begin");
        if is_begin && is_txn_begin {
            if let (Some(call), Some(purpose)) = (
                line.get("id").and_then(serde_json::Value::as_u64),
                line.get("args")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|args| args.strip_prefix("purpose="))
                    .filter(|purpose| !purpose.is_empty()),
            ) {
                claim_by_call.insert(call, (purpose.to_owned(), row_author(line)));
            }
        }
    }

    let mut facts: Vec<panel::TxnFact> = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(txn) = app.txns.get(&TxnId::new(id)) {
            let started = txn.started_at_ms().max(0) as u64;
            let ended = txn.ended_at_ms().map(|ended| ended.max(0) as u64);
            let duration = ended
                .map(|ended| ended.saturating_sub(started))
                .unwrap_or_else(|| now_ms.saturating_sub(started));
            facts.push(panel::TxnFact {
                id: id.clone(),
                purpose: txn.purpose().to_owned(),
                author: panel::holder_label(txn.by()),
                session: txn.session().map(|session| session.as_str().to_owned()),
                work_session: txn.work_session().map(|work| work.as_str().to_owned()),
                state: crate::txns::state_name(txn.state()).to_owned(),
                reason: txn.reason().map(str::to_owned),
                started_at_ms: started,
                ended_at_ms: ended,
                calls: txn.calls(),
                failures: txn.failures(),
                refusals: txn.refusals(),
                duration_ms: duration,
                retained: true,
            });
            continue;
        }

        // The audit keeps the work and the claim its declaration row wrote; the receipt, its counts
        // and its ending are this process's, and they died with it. A declaration whose begin row is
        // outside the bounded tail leaves the claim unretained too.
        let mut started: Option<u64> = None;
        let mut claim: Option<(String, String)> = None;
        for line in lines
            .iter()
            .filter(|line| line.get("txn").and_then(serde_json::Value::as_str) == Some(id.as_str()))
        {
            if let Some(at) = line.get("ts_ms").and_then(serde_json::Value::as_u64) {
                started = Some(started.map_or(at, |seen| seen.min(at)));
            }
            if claim.is_none() {
                claim = line
                    .get("id")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|call| claim_by_call.get(&call))
                    .cloned();
            }
        }
        let Some(started) = started else {
            continue;
        };
        let (purpose, author) = claim.unwrap_or_default();
        facts.push(panel::TxnFact {
            id: id.clone(),
            purpose,
            author,
            session: None,
            // The receipt is gone; no work id is invented for an audit-only group.
            work_session: None,
            state: "unknown".to_owned(),
            reason: None,
            started_at_ms: started,
            ended_at_ms: None,
            calls: 0,
            failures: 0,
            refusals: 0,
            duration_ms: 0,
            retained: false,
        });
    }

    // Stable newest-first, so the ledger and the timeline cannot disagree about order.
    facts.sort_by_key(|fact| std::cmp::Reverse(fact.started_at_ms));
    facts
}
