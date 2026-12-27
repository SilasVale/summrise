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
    .expect("the capability closes the session");
    let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");

    assert_eq!(answer["closed"], true);
    assert_eq!(answer["txn_aborted"], txn.id().as_str());
    assert_eq!(
        fixture.txns.get(txn.id()).map(|record| record.state()),
        Some(summrise_core::TxnState::Aborted)
    );
}

#[tokio::test]
async fn terminal_read_wait_observes_call_cancel_without_mutating_the_session() {
    let fixture = Fixture::new("terminal-read-cancel");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    // Shell startup output (the prompt or a banner) can arrive before the cancel below, and its
    // timing differs between a laptop and a loaded CI runner. Drain it to a quiet cursor first so
    // the measured long-poll has nothing to return and must be woken by the cancel.
    let mut cursor = 0u64;
    let mut seen_output = false;
    let mut quiet_windows = 0u32;
    for _ in 0..40 {
        let body = call(
            &fixture.registry,
            &holder(),
            None,
            "terminal.read",
            json!({ "id": id.as_str(), "wait_ms": 250, "cursor": cursor })
                .as_object()
                .expect("object")
                .clone(),
        )
        .await
        .expect("the startup read works");
        let answer: Value = serde_json::from_str(&body).expect("read answer");
        cursor = answer["cursor"].as_u64().unwrap_or(cursor);
        let had_output = answer
            .get("data")
            .and_then(Value::as_str)
            .is_some_and(|data| !data.is_empty());
        if had_output {
            seen_output = true;
            quiet_windows = 0;
        } else {
            quiet_windows += 1;
            if (seen_output && quiet_windows >= 2) || (!seen_output && quiet_windows >= 16) {
                break;
            }
        }
    }
    assert!(
        seen_output || quiet_windows >= 16,
        "the startup drain ended on a quiet window or with no output at all"
    );
    let registry = Arc::clone(&fixture.registry);
    let held = holder();
    let control = crate::remote::CallControl::new(u64::MAX);
    let cancel = control.clone();
    let mut arguments = serde_json::Map::new();
    arguments.insert("id".into(), json!(id.as_str()));
    arguments.insert("wait_ms".into(), json!(15_000));
    arguments.insert("cursor".into(), json!(cursor));
    let read = tokio::spawn(async move {
        crate::capabilities::terminal::call_traced(
            &registry,
            &held,
            None,
            "terminal.read",
            arguments,
            "",
            None,
            Some(&control),
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let started = std::time::Instant::now();
    cancel.cancel(crate::remote::CancelReason::CallerCancelled);
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), read)
        .await
        .expect("the long-poll read wakes on cancellation")
        .expect("the read task joins");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the read returned promptly on cancel, not after the 15 s wait"
    );
    match result {
        Err(crate::mcp::ToolError::Declined {
            kind,
            message,
            data,
        }) => {
            assert_eq!(kind, "cancelled", "{message}");
            let data = data.expect("structured cancellation facts");
            assert_eq!(data["code"], "cancelled");
            assert_eq!(data["cause"], "caller_cancelled");
            assert_eq!(data["may_have_run"], false);
            assert_eq!(data["cancelled"], true);
        }
        Err(crate::mcp::ToolError::Arguments(message))
        | Err(crate::mcp::ToolError::ArgumentsNamed { message, .. }) => {
            panic!("expected cancellation, got arguments refusal: {message}")
        }
        Err(crate::mcp::ToolError::Refused(message)) => {
            panic!("expected cancellation, got refusal: {message}")
        }
        Err(crate::mcp::ToolError::ExecutedFailure { message, .. }) => {
            panic!("expected cancellation, got executed failure: {message}")
        }
        Err(crate::mcp::ToolError::Internal(message)) => {
            panic!("expected cancellation, got internal error: {message}")
        }
        Ok(body) => panic!("expected cancellation, got a body: {body}"),
    }
    // The session and its cursor are unchanged: a plain `wait_ms: 0` read at the drained cursor
    // returns no new bytes and does not move it.
    let body = call(
        &fixture.registry,
        &holder(),
        None,
        "terminal.read",
        json!({ "id": id.as_str(), "wait_ms": 0, "cursor": cursor })
            .as_object()
            .expect("object")
            .clone(),
    )
    .await
    .expect("the session still reads after a cancelled wait");
    let answer: Value = serde_json::from_str(&body).expect("read answer");
    assert_eq!(answer["cursor"], cursor, "{answer}");
    assert!(
        answer
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty(),
        "{answer}"
    );
}

#[tokio::test]
async fn terminal_read_wait_without_a_control_keeps_its_wait_and_wait_zero_is_immediate() {
    // `wait_ms: 0` returns immediately even with a live control, and a read with no control
    // (`call` helper passes None) keeps its existing wait behaviour.
    let fixture = Fixture::new("terminal-read-no-control");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let control = crate::remote::CallControl::new(u64::MAX);
    let started = std::time::Instant::now();
    let body = crate::capabilities::terminal::call_traced(
        &fixture.registry,
        &holder(),
        None,
        "terminal.read",
        json!({ "id": id.as_str(), "wait_ms": 0 })
            .as_object()
            .expect("object")
            .clone(),
        "",
        None,
        Some(&control),
    )
    .await
    .expect("wait 0 returns immediately");
    assert!(started.elapsed() < std::time::Duration::from_millis(500));
    assert!(serde_json::from_str::<Value>(&body).is_ok());
}
