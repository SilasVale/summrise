//! The MCP surface's own tests: the answer shape of `terminal.close`.

use super::*;

#[tokio::test]
async fn terminal_close_reports_no_aborted_transaction_as_null() {
    let fixture = Fixture::new("terminal-close-no-txn-answer");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");

    let body = call(
        &fixture.registry,
        &holder(),
        None,
        "terminal.close",
        json!({ "id": id.as_str() })
            .as_object()
            .expect("object")
            .clone(),
    )
    .await
    .ok()
    .expect("the capability closes the session");

    let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");
    assert_eq!(answer["closed"], true);
    assert_eq!(
        answer
            .get("txn_aborted")
            .expect("the close answer names txn_aborted"),
        &Value::Null,
        "a close with no session transaction explicitly reports no abort: {answer}"
    );
}

#[tokio::test]
async fn terminal_close_reports_the_aborted_transaction_id() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-abort-answer");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    let body = call(
        &fixture.registry,
        &holder(),
        None,
        "terminal.close",
        json!({ "id": id.as_str() })
            .as_object()
            .expect("object")
            .clone(),
    )
    .await
    .ok()
    .expect("the capability closes the session");
    let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");

    assert_eq!(answer["closed"], true);
    assert_eq!(answer["txn_aborted"], txn.id().as_str());
    assert_eq!(
        fixture.txns.get(txn.id()).map(|record| record.state()),
        Some(summrise_core::TxnState::Aborted)
    );
}
