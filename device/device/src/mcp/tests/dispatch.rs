use super::super::*;
use super::*;

#[tokio::test]
async fn the_dispatch_seam_is_one_path_for_every_door() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-dispatch-seam");
    let answer = server
        .dispatch(Call {
            tool: "state.get",
            arguments: serde_json::Map::new(),
            caller: Caller::Owner,
        })
        .await;
    assert!(answer.outcome.is_ok(), "the seam runs the capability");
    assert!(
        answer.journal_seq.is_some(),
        "the call is a journal row, whichever door parsed it"
    );

    let refused = server
        .dispatch(Call {
            tool: "no.such.tool",
            arguments: serde_json::Map::new(),
            caller: Caller::Owner,
        })
        .await;
    assert!(
        matches!(refused.outcome, Err(CallFailure::Arguments(_))),
        "policy runs at the seam, before any capability"
    );
    assert!(refused.journal_seq.is_some(), "the refusal is still a row");

    let grant = grant_for(&["host.facts"]);
    let granted = server
        .dispatch(Call {
            tool: "host.facts",
            arguments: serde_json::Map::new(),
            caller: Caller::Granted {
                grant: &grant,
                arrival: super::super::Arrival::Mesh,
                peer: Some("peer-seam"),
                trace: Some("seam-mesh"),
            },
        })
        .await;
    assert!(
        granted.outcome.is_ok(),
        "a granted mesh door runs the same seam"
    );
    assert!(
        granted.journal_seq.is_some(),
        "the mesh door is still one row"
    );
}
#[tokio::test]
async fn every_door_is_one_policy_pass_and_one_call_record() {
    let (server, config, bus, _dir) = journaled_server("mcp-one-pair-per-door");
    let grant = grant_for(&["state.get"]);
    let scopes = ["state.get".to_owned()];

    for (label, caller, door, trace) in door_callers(&grant, &scopes) {
        let journal_before = journal_of(&bus).len();
        let audit_before = audit_lines_of(&config).len();

        let answer = server
            .dispatch(Call {
                tool: "state.get",
                arguments: serde_json::Map::new(),
                caller,
            })
            .await;

        assert!(answer.outcome.is_ok(), "{label}: the allowed call runs");
        assert!(answer.journal_seq.is_some(), "{label}: the call has a row");

        let journal = journal_of(&bus);
        let calls = journal[journal_before..]
            .iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect::<Vec<_>>();
        assert_eq!(
            calls.len(),
            2,
            "{label}: one started and one terminal event, never a second pair: {calls:?}"
        );
        assert_eq!(calls[0].kind, "call.started", "{label}: {calls:?}");
        assert_eq!(calls[1].kind, "call.finished", "{label}: {calls:?}");
        assert_eq!(
            calls[0].trace, calls[1].trace,
            "{label}: both halves carry one trace: {calls:?}"
        );
        assert!(calls[0].trace.is_some(), "{label}: the pair is joinable");
        if let Some(trace) = trace {
            assert_eq!(
                calls[0].trace,
                Some(json!({ "call": trace })),
                "{label}: the console's trace is kept, not re-minted: {calls:?}"
            );
        }
        assert_eq!(
            calls[1].seq,
            calls[0].seq + 1,
            "{label}: the pair is adjacent, so nothing else was recorded in between"
        );
        for event in &calls {
            assert_eq!(
                event.payload["door"], door,
                "{label}: the row names the door it arrived through: {event:?}"
            );
        }

        let audit = audit_lines_of(&config);
        let written = &audit[audit_before..];
        assert_eq!(
            written.len(),
            2,
            "{label}: one authorization decision, written once: {written:?}"
        );
        assert_eq!(written[0]["event"], "begin", "{label}: {written:?}");
        assert_eq!(written[0]["decision"], "allow", "{label}: {written:?}");
        assert_eq!(written[1]["event"], "end", "{label}: {written:?}");
        assert_eq!(
            written[0]["id"], written[1]["id"],
            "{label}: the halves share one call id: {written:?}"
        );
        assert_eq!(
            written[0]["transport"], door,
            "{label}: the audit names the same door: {written:?}"
        );
    }
}
#[tokio::test]
async fn an_assertion_frame_is_one_policy_pass_and_one_call_record() {
    let (server, config, bus, _dir) = journaled_server("mcp-principal-one-pair");
    let server = server.with_c1_verify(true);
    assert!(server.c1_verify(), "the door carries the documented flag");
    let target = format!("mcp:{}", "ab".repeat(32));
    let pin = crate::node::WorkspacePin::from_credential(&"07".repeat(16), 1);
    let door = crate::remote::PrincipalDoor {
        target: &target,
        pin: Some(pin),
        replay: server.principal_replay(),
        root_key: Some(ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
    };
    let now = crate::http::now_ms().max(0) as u64;
    let credential = crate::remote::tests::signed_principal_at(
        &target,
        summrise_protocol::Role::Operator,
        None,
        now,
    );
    let request = crate::remote::tests::served_request();
    let admitted = crate::remote::admit_principal(
        &credential,
        &door,
        &crate::principal::RequestBinding::Mcp(&request),
        now as i64,
    )
    .expect("a signed principal is admitted once");
    let caller = Caller::Principal {
        principal: &admitted,
        arrival: super::super::Arrival::Console,
        trace: Some("principal-1"),
    };

    let journal_before = journal_of(&bus).len();
    let audit_before = audit_lines_of(&config).len();
    let answer = server
        .dispatch(Call {
            tool: "state.get",
            arguments: serde_json::Map::new(),
            caller,
        })
        .await;
    assert!(answer.outcome.is_ok(), "the allowed call runs");
    assert!(answer.journal_seq.is_some(), "the call has one row");

    let journal = journal_of(&bus);
    let calls = journal[journal_before..]
        .iter()
        .filter(|event| event.kind.starts_with("call."))
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 2, "one journal pair, not two: {calls:?}");
    assert_eq!(calls[0].kind, "call.started");
    assert_eq!(calls[1].kind, "call.finished");
    assert_eq!(calls[0].trace, Some(json!({ "call": "principal-1" })));

    let written = &audit_lines_of(&config)[audit_before..];
    assert_eq!(written.len(), 2, "one audit pair, not two: {written:?}");
    assert_eq!(written[0]["event"], "begin");
    assert_eq!(written[0]["decision"], "allow");
    assert_eq!(written[1]["event"], "end");
    assert_eq!(written[0]["id"], written[1]["id"]);
    assert_eq!(written[0]["transport"], "console");
    assert!(
        serde_json::to_string(written).is_ok_and(|text| !text.contains("07070707")),
        "the audit names no principal id"
    );
}
#[tokio::test]
async fn a_refused_call_is_one_pair_never_two() {
    let (server, config, bus, _dir) = journaled_server("mcp-refused-one-pair");
    let grant = grant_for(&["state.get"]);
    let scopes = ["state.get".to_owned()];

    for (label, caller, door, trace) in door_callers(&grant, &scopes) {
        let journal_before = journal_of(&bus).len();
        let audit_before = audit_lines_of(&config).len();

        let answer = server
            .dispatch(Call {
                tool: "no.such.tool",
                arguments: serde_json::Map::new(),
                caller,
            })
            .await;

        assert!(answer.outcome.is_err(), "{label}: the call is refused");
        assert!(
            answer.journal_seq.is_some(),
            "{label}: the refusal has a row"
        );

        let journal = journal_of(&bus);
        let calls = journal[journal_before..]
            .iter()
            .filter(|event| event.kind.starts_with("call."))
            .collect::<Vec<_>>();
        assert_eq!(
            calls.len(),
            2,
            "{label}: a refusal is one pair, never a second started or a second denial: {calls:?}"
        );
        assert_eq!(calls[0].kind, "call.started", "{label}: {calls:?}");
        assert_eq!(
            calls[1].kind, "call.denied",
            "{label}: the terminal half is the denial: {calls:?}"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|event| event.kind == "call.started")
                .count(),
            1,
            "{label}: exactly one started half"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|event| event.kind == "call.denied")
                .count(),
            1,
            "{label}: exactly one denial"
        );
        assert_eq!(
            calls[0].trace, calls[1].trace,
            "{label}: both halves carry one trace: {calls:?}"
        );
        if let Some(trace) = trace {
            assert_eq!(
                calls[0].trace,
                Some(json!({ "call": trace })),
                "{label}: the console's trace is kept: {calls:?}"
            );
        }
        assert_eq!(
            calls[1].seq,
            calls[0].seq + 1,
            "{label}: the pair is adjacent"
        );
        assert_eq!(
            calls[1].payload["door"], door,
            "{label}: the denial names the door: {calls:?}"
        );

        let audit = audit_lines_of(&config);
        let written = &audit[audit_before..];
        assert_eq!(
            written.len(),
            2,
            "{label}: one begin and one end row, no second decision: {written:?}"
        );
        assert_eq!(written[0]["event"], "begin", "{label}: {written:?}");
        assert_eq!(written[0]["decision"], "deny", "{label}: {written:?}");
        assert_eq!(written[1]["event"], "end", "{label}: {written:?}");
        assert_eq!(
            written[0]["id"], written[1]["id"],
            "{label}: the halves share one call id: {written:?}"
        );
    }
}
#[tokio::test]
async fn a_console_token_scope_authorizes_without_a_grant() {
    let (server, config, _dir) = console_server("console-token");
    let scopes: Vec<String> = Vec::new();
    let caller = super::super::Caller::Console {
        token_id: "tok-1",
        scopes: &scopes,
        allow_destructive: false,
        arrival: super::super::Arrival::Console,
        trace: None,
    };
    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "files.read", "arguments": { "path": "x" } }
            }),
            caller,
        )
        .await;
    // The denial is a JSON-RPC error on the wire, not a flagged tool result: the empty token
    // scope never reaches the capability.
    assert_eq!(reply["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("does not cover"),
        "{reply}"
    );
    // The refusal names the record an operator can act on: a token id is what `/tokens` shows
    // and what revocation takes, and without it the line cannot be tied to a credential.
    let lines = audit_lines_of(&config);
    assert_eq!(lines[0]["token_id"], "tok-1", "{lines:?}");
    assert_eq!(lines[1]["token_id"], "tok-1", "{lines:?}");
}
/// **THE MACHINE'S OWN DOORS KEEP DEVICE-SCOPE.** The console's operator inherits its
/// transaction; the install door has no slot to inherit from, so it names its record on the
/// call — the same contract the direct `/mcp` client follows.
#[tokio::test]
async fn the_console_operator_and_the_install_door_keep_device_scope() {
    let (server, config, _dir) = console_server("mcp-gate-machine-doors");
    let owner = super::super::Caller::Owner;
    let install_txn = txn_id_of(
        &call_as(
            &server,
            owner,
            "txn.begin",
            json!({ "purpose": "the owner's machine work" }),
        )
        .await,
    );
    let wrote = call_as(
        &server,
        owner,
        "files.write",
        json!({
            "path": "owner.txt",
            "content": "written by the owner",
            "txn": install_txn
        }),
    )
    .await;
    assert_eq!(wrote["result"]["isError"], false, "{wrote}");

    let scopes = vec!["txn.begin".to_owned(), "files.write".to_owned()];
    let operator = super::super::Caller::Console {
        token_id: "operator",
        scopes: &scopes,
        allow_destructive: true,
        arrival: super::super::Arrival::Console,
        trace: None,
    };
    let operator_txn = txn_id_of(
        &call_as(
            &server,
            operator,
            "txn.begin",
            json!({ "purpose": "your console on this machine" }),
        )
        .await,
    );
    let wrote = call_as(
        &server,
        operator,
        "files.write",
        json!({ "path": "operator.txt", "content": "written by the operator" }),
    )
    .await;
    assert_eq!(wrote["result"]["isError"], false, "{wrote}");

    assert_eq!(
        fs::read_to_string(config.files_root.join("owner.txt")).expect("the owner's file"),
        "written by the owner"
    );
    assert_eq!(
        fs::read_to_string(config.files_root.join("operator.txt")).expect("the operator's file"),
        "written by the operator"
    );
    let lines = audit_lines_of(&config);
    let written: Vec<&Value> = lines
        .iter()
        .filter(|line| line["event"] == "begin" && line["tool"] == "files.write")
        .collect();
    assert_eq!(written.len(), 2, "{lines:?}");
    assert_eq!(written[0]["txn"], json!(install_txn), "{lines:?}");
    assert_eq!(
        written[1]["txn"],
        json!(operator_txn),
        "the operator's call inherits its device-scope transaction: {lines:?}"
    );
}
