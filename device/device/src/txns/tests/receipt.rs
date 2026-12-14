//! The receipt and the observation counters.

use super::*;

#[test]
fn the_receipt_puts_the_declaration_beside_the_observation() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Token, Some("srm_a"));
    let txn = registry
        .begin(
            by.clone(),
            "two writes and a denial",
            Some(session("session-1")),
            None,
            100,
        )
        .expect("a purpose is one line");
    registry.record_call(txn.id());
    registry.record_call(txn.id());
    registry.record_failure(txn.id());
    registry.record_refusal(txn.id());

    let receipt = registry
        .end(txn.id(), &by, TxnState::Committed, None, None, 1_350)
        .expect("its author ends it");
    assert_eq!(receipt.purpose, "two writes and a denial");
    assert_eq!(receipt.by, by);
    assert_eq!(receipt.state, TxnState::Committed);
    assert_eq!(
        (receipt.calls, receipt.failures, receipt.refusals),
        (2, 1, 1)
    );
    assert_eq!(receipt.duration_ms, 1_250);
    assert_eq!(
        receipt.goal_at_end, None,
        "an unchanged goal is not restated"
    );
    let json = receipt.to_json();
    assert_eq!(json["purpose"], "two writes and a denial");
    assert_eq!(json["observed"]["duration_ms"], 1_250);
    assert!(json.get("goal_at_end").is_none());
    assert_eq!(json["state"], "committed");
    assert_eq!(json["session"], "session-1");
    assert_eq!(json["by"]["kind"], "token");
}

#[test]
fn an_ended_record_observes_nothing_more() {
    let registry = TxnRegistry::new("test");
    let by = holder(HolderKind::Install, None);
    let txn = begin(&registry, by.clone(), None).expect("a begin");
    registry
        .end(txn.id(), &by, TxnState::Committed, None, None, 20)
        .expect("its author ends it");
    registry.record_call(txn.id());
    registry.record_failure(txn.id());
    registry.record_refusal(txn.id());
    let ended = registry.get(txn.id()).expect("retained");
    assert_eq!(
        (ended.calls(), ended.failures(), ended.refusals()),
        (0, 0, 0),
        "a receipt is not rewritten after it is issued"
    );
}
