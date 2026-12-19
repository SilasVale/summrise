use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn an_old_console_journal_txn_argument_is_stripped_before_the_parser() {
    let (server, config, _bus, _dir) = journaled_server("mcp-journal-old-console-txn");
    assert!(
        server
            .txns()
            .working_device_scope(&summrise_core::Holder::install())
            .is_none(),
        "the old console's stray id is not a working transaction"
    );

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "journal.read",
                    "arguments": { "limit": 5, "txn": "old-console-txn" }
                }
            }),
            Caller::Owner,
        )
        .await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("journal.read answers one JSON document");
    assert_eq!(document["journal"], true, "{document}");

    let lines = audit_lines_of(&config);
    let begin = audit_half(&lines, "journal.read", "begin");
    assert_eq!(begin["decision"], "allow", "{begin}");
    assert!(
        begin["txn"].is_null(),
        "the stray txn is not audited: {begin}"
    );
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == begin["id"])
        .expect("the journal read has an end line");
    assert!(end["txn"].is_null(), "the exempt read has no txn: {end}");
}
#[tokio::test]
async fn journal_read_answers_the_newest_rows_with_their_own_frame() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-window");
    let reply = tools_call(&server, "files.list", json!({ "path": "." })).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");

    let reply = tools_call(&server, "journal.read", json!({ "limit": 2 })).await;
    let document = read_window_of(&reply);
    assert_eq!(document["journal"], true, "{document}");
    let rows = document["rows"].as_array().expect("rows are an array");
    assert_eq!(
        rows.len(),
        2,
        "the window is the limit it was asked for: {document}"
    );
    // Newest first, and each row carries the envelope's own frame.
    assert!(
        rows[0]["seq"].as_u64() >= rows[1]["seq"].as_u64(),
        "rows are newest first: {document}"
    );
    for row in rows {
        assert!(row["seq"].as_u64().unwrap_or(0) > 0, "{row}");
        assert!(
            row["ts"].as_str().is_some_and(|ts| !ts.is_empty()),
            "a row carries the machine's own clock: {row}"
        );
        assert!(
            row["type"].as_str().is_some_and(|kind| !kind.is_empty()),
            "a row names its kind: {row}"
        );
        assert!(
            row["payload_bytes"].as_u64().is_some(),
            "every row says how much its payload held: {row}"
        );
    }
    // The journal holds more than these two, and the answer says so.
    assert_eq!(
        document["more"], true,
        "the window was cut, and the answer must say so: {document}"
    );
}
#[tokio::test]
async fn journal_read_carries_a_door_whose_started_half_is_one_row_past_the_page() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-door-boundary");
    let reply = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");

    // The newest rows are this read's own `call.started` and then the outcome under test; the
    // outcome's arrival is the row below the page of two. Reading one row past the page is what
    // keeps the door on the outcome.
    let document =
        read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 2 })).await);
    let rows = document["rows"].as_array().expect("rows are an array");
    assert_eq!(rows.len(), 2, "the page is its limit: {document}");
    let outcome = rows
        .iter()
        .find(|row| row["type"] == "call.finished" && row["tool"] == "host.facts")
        .unwrap_or_else(|| panic!("the page holds the call's outcome: {document}"));
    assert_eq!(
        outcome["door"], "loopback",
        "the door crossed the page boundary from the started half: {document}"
    );
    assert_eq!(
        document["more"], true,
        "the row below the page still exists: {document}"
    );
}
#[tokio::test]
async fn a_journal_read_refusal_names_the_rule_and_never_the_value() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-refusal");
    // The bound is the rule; the number that crossed it is the caller's.
    let reply = tools_call(&server, "journal.read", json!({ "limit": 201 })).await;
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("between 1 and 200"),
        "the refusal states the bound: {message}"
    );
    assert!(
        !message.contains("201"),
        "the refusal never echoes the value: {message}"
    );
    // An unknown argument is the caller's bytes too; the rule is the two keys this tool takes.
    let reply = tools_call(
        &server,
        "journal.read",
        json!({ "limit": 5, "secret_argument": "SENTINELVALUE" }),
    )
    .await;
    let message = reply["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("`limit`") && message.contains("`before_seq`"),
        "the refusal names the rule: {message}"
    );
    assert!(
        !message.contains("secret_argument") && !message.contains("SENTINELVALUE"),
        "no argument name or value reaches the sentence: {message}"
    );
}
#[tokio::test]
async fn journal_read_pages_older_rows_behind_a_sequence() {
    let (server, _config, bus, _dir) = journaled_server("mcp-journal-read-page");
    for _ in 0..3 {
        let reply = tools_call(&server, "host.facts", json!({})).await;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
    }
    let document =
        read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 2 })).await);
    let rows = document["rows"].as_array().expect("rows are an array");
    let oldest_shown = rows
        .last()
        .and_then(|row| row["seq"].as_u64())
        .expect("the page names a sequence");

    let next = read_window_of(
        &tools_call(
            &server,
            "journal.read",
            json!({ "limit": 2, "before_seq": oldest_shown }),
        )
        .await,
    );
    let next_rows = next["rows"].as_array().expect("rows are an array");
    assert!(
        next_rows
            .iter()
            .all(|row| row["seq"].as_u64().unwrap_or(0) < oldest_shown),
        "`before_seq` is exclusive, so a page never repeats a row: {next}"
    );
    assert!(
        next_rows
            .iter()
            .any(|row| row["seq"].as_u64().unwrap_or(0) < oldest_shown),
        "the journal holds older rows than the first page: {next}"
    );
    assert!(
        bus.last_seq() >= oldest_shown,
        "the fixture's journal is the one being read"
    );
}
#[tokio::test]
async fn journal_read_summarises_a_call_without_its_payload() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-read-call");
    let call = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(call["result"]["isError"], false, "{call}");

    // The call's outcome is somewhere in the newest rows; read enough to be sure it is included.
    let document =
        read_window_of(&tools_call(&server, "journal.read", json!({ "limit": 20 })).await);
    let rows = document["rows"].as_array().expect("rows are an array");
    let finished = rows
        .iter()
        .find(|row| row["type"] == "call.finished")
        .unwrap_or_else(|| panic!("the call's outcome is retained: {document}"));
    assert_eq!(
        finished["tool"], "host.facts",
        "a call row names its tool: {finished}"
    );
    assert_eq!(
        finished["ok"], true,
        "a call row carries its outcome: {finished}"
    );
    assert_eq!(
        finished["door"], "loopback",
        "a call row carries the door it arrived by: {finished}"
    );
    assert!(
        finished["trace"]
            .as_str()
            .is_some_and(|trace| !trace.is_empty()),
        "a call row carries the trace it is joined by: {finished}"
    );
    // **THE SUMMARY IS THE POINT.** The payload's facts are not relayed: a read that carried
    // them would let one call answer with a machine's file contents.
    assert!(
        finished.get("payload").is_none(),
        "no row relays a payload: {finished}"
    );
    assert!(
        finished["payload_bytes"].as_u64().unwrap_or(0) > 0,
        "the payload's size stands in for its contents: {finished}"
    );
}
#[tokio::test]
async fn journal_read_without_a_journal_answers_that_there_is_none() {
    let (server, _config, _dir) = console_server("mcp-journal-read-absent");

    let reply = tools_call(&server, "journal.read", json!({ "limit": 5 })).await;
    assert_eq!(
        reply["result"]["isError"], false,
        "no journal is a fact, not a failure: {reply}"
    );
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("journal.read answers one JSON document");
    assert_eq!(
        document,
        json!({
            "journal": false,
            "oldest_seq": 0,
            "last_seq": 0,
            "rows": [],
            "more": false,
        }),
        "a device with no journal says so instead of answering an empty window: {document}"
    );
}
#[tokio::test]
async fn journal_read_refuses_a_window_it_cannot_serve() {
    for (index, arguments) in [
        json!({}),
        json!({ "limit": 0 }),
        json!({ "limit": 201 }),
        json!({ "limit": -1 }),
        json!({ "limit": "5" }),
        json!({ "limit": 5, "before_seq": 0 }),
        json!({ "limit": 5, "before_seq": "7" }),
        json!({ "limit": 5, "traces": ["call-1"] }),
    ]
    .into_iter()
    .enumerate()
    {
        // O9 refusal storm control budgets five refused calls per caller and tool per minute.
        // These cases pin the parser's JSON-RPC `-32602` refusals, not the budget, so each gets a
        // fresh device and its own budget; the budget itself is pinned by `mcp::refusal`.
        let (server, _config, _bus, _dir) =
            journaled_server(&format!("mcp-journal-read-malformed-{index}"));
        let reply = tools_call(&server, "journal.read", arguments.clone()).await;
        let error = reply
            .get("error")
            .unwrap_or_else(|| panic!("a malformed window is refused: {arguments} -> {reply}"));
        assert_eq!(
            error["code"], -32602,
            "the refusal is a protocol error: {arguments} -> {reply}"
        );
        let message = error["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("journal.read"),
            "the refusal names the tool: {message}"
        );
    }
}
#[tokio::test]
async fn journal_get_finds_a_call_the_journal_retains() {
    let (server, _config, bus, _dir) = journaled_server("mcp-journal-get-found");
    let reply = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let trace = call_traces(&bus)
        .pop()
        .expect("the call wrote a pair with a trace");

    let reply = tools_call(&server, "journal.get", json!({ "traces": [trace.clone()] })).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
    assert_eq!(document["journal"], true, "{document}");
    assert_eq!(
        document["traces"],
        json!([trace]),
        "the asked trace is retained, in the order asked: {document}"
    );
    assert_eq!(
        document["missing"],
        json!([]),
        "a retained trace is not missing: {document}"
    );
    assert!(
        document["last_seq"].as_u64().unwrap_or(0) > 0,
        "the journal's bounds are its own: {document}"
    );
    assert_eq!(
        document["bounded"], false,
        "a journal this small is scanned whole: {document}"
    );
    assert!(
        document["scanned"].as_u64().unwrap_or(0) > 0,
        "the scan says how many rows it read: {document}"
    );
}
#[tokio::test]
async fn journal_get_names_an_unknown_trace_as_missing() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-get-missing");

    let reply = tools_call(
        &server,
        "journal.get",
        json!({ "traces": ["call-not-here"] }),
    )
    .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
    assert_eq!(document["journal"], true, "{document}");
    assert_eq!(
        document["traces"],
        json!([]),
        "nothing in the journal carries the asked trace: {document}"
    );
    assert_eq!(
        document["missing"],
        json!(["call-not-here"]),
        "a trace the retained journal does not hold is missing: {document}"
    );
}
#[tokio::test]
async fn journal_get_without_a_journal_answers_that_there_is_none() {
    let (server, _config, _dir) = console_server("mcp-journal-get-absent");

    let reply = tools_call(&server, "journal.get", json!({ "traces": ["call-1"] })).await;
    assert_eq!(
        reply["result"]["isError"], false,
        "no journal is a fact, not a failure: {reply}"
    );
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("journal.get answers one JSON document");
    assert_eq!(
        document,
        json!({
            "journal": false,
            "oldest_seq": 0,
            "last_seq": 0,
            "scanned": 0,
            "bounded": false,
            "traces": [],
            "missing": [],
        }),
        "a device with no journal says so instead of guessing: {document}"
    );
}
#[tokio::test]
async fn journal_get_refuses_a_malformed_trace_list() {
    let too_long = "a".repeat(129);
    let too_many = vec!["a"; 513];
    for (index, arguments) in [
        json!({}),
        json!({ "traces": "call-1" }),
        json!({ "traces": [] }),
        json!({ "traces": [7] }),
        json!({ "traces": [""] }),
        json!({ "traces": [too_long] }),
        json!({ "traces": too_many }),
    ]
    .into_iter()
    .enumerate()
    {
        // O9 refusal storm control budgets five refused calls per caller and tool per minute;
        // a fresh device per malformed case keeps the protocol error under test from being
        // pre-empted by the budget after the fifth refused call.
        let (server, _config, _bus, _dir) =
            journaled_server(&format!("mcp-journal-get-malformed-{index}"));
        let reply = tools_call(&server, "journal.get", arguments.clone()).await;
        assert!(
            reply.get("result").is_none(),
            "a malformed list is a protocol error, not an answer: {arguments} {reply}"
        );
        assert_eq!(
            reply["error"]["code"],
            json!(-32602),
            "invalid params is JSON-RPC's protocol code: {arguments} {reply}"
        );
        let message = reply["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.starts_with("journal.get: ") && message.len() > "journal.get: ".len(),
            "the refusal names the tool and the rule: {arguments} {message:?}"
        );
    }
}
#[tokio::test]
async fn journal_day_counts_the_day_by_door_and_failure() {
    let (server, _config, bus, _dir) = journaled_server("mcp-journal-day-doors");
    let now = crate::http::now_ms() as u64;
    let publish = |kind: &str, call: &str, payload: Value| {
        bus.publish_traced(
            summrise_bus::Plane::Control,
            kind,
            None,
            Some(call),
            payload,
        )
        .expect("the journal writes")
    };
    publish(
        "call.started",
        "direct-1",
        json!({ "tool": "files.read", "door": "loopback" }),
    );
    publish(
        "call.finished",
        "direct-1",
        json!({ "tool": "files.read", "ok": true }),
    );
    publish(
        "call.started",
        "panel-1",
        json!({ "tool": "screen.capture", "door": "panel" }),
    );
    publish(
        "call.denied",
        "panel-1",
        json!({ "tool": "screen.capture", "ok": false, "reason": "denied" }),
    );
    // An outcome with no started half in the journal: its door is not a guess.
    publish(
        "call.finished",
        "nobody-1",
        json!({ "tool": "host.facts", "ok": true }),
    );

    let document = day_of(&server, now - 3_600_000, now + 60_000).await;

    assert_eq!(document["journal"], true, "{document}");
    assert_eq!(document["day_start_ms"], json!(now - 3_600_000));
    assert_eq!(document["day_end_ms"], json!(now + 60_000));
    // The read's own started half is a row of the day too; it has no outcome yet, so it is not a
    // call in any bucket. The read is a bare AI call, so its ad-hoc auto task emits one
    // `task.started` row as well (D4 C).
    assert_eq!(document["scanned"], 7, "{document}");
    assert_eq!(document["more"], false, "{document}");
    assert_eq!(
        document["calls"]["loopback"],
        json!({ "calls": 1, "failed": 0 })
    );
    assert_eq!(
        document["calls"]["panel"],
        json!({ "calls": 1, "failed": 1 })
    );
    assert_eq!(
        document["calls"]["console"],
        json!({ "calls": 0, "failed": 0 })
    );
    assert_eq!(
        document["calls"]["mesh"],
        json!({ "calls": 0, "failed": 0 })
    );
    assert_eq!(
        document["calls"]["unknown"],
        json!({ "calls": 1, "failed": 0 })
    );
    assert_eq!(document["oldest_seq"], 1);
    // The read's auto `task.started` and its own `call.started` are the newest rows while it
    // runs; the started half is the last one written.
    assert_eq!(document["last_seq"], 7);
    assert!(
        document["oldest_ts"]
            .as_str()
            .is_some_and(|ts| !ts.is_empty()),
        "the answer names where the record starts: {document}"
    );
}
#[tokio::test]
async fn journal_day_reads_a_door_from_below_the_range() {
    let (server, config, _dir) = console_server("mcp-journal-day-below");
    let bus =
        Arc::new(summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"));
    bus.publish_traced_at(
        summrise_bus::Plane::Control,
        "call.started",
        None,
        Some("t-cross"),
        "1970-01-01T00:00:10Z",
        json!({ "tool": "runs.exec", "door": "mesh" }),
    )
    .expect("the started half is recorded");
    bus.publish_traced_at(
        summrise_bus::Plane::Control,
        "call.finished",
        None,
        Some("t-cross"),
        "1970-01-01T00:00:20Z",
        json!({ "tool": "runs.exec", "ok": true }),
    )
    .expect("the outcome half is recorded");
    let server = server.with_bus(Some(Arc::clone(&bus)));

    let document = day_of(&server, 20_000, 30_000).await;

    assert_eq!(
        document["scanned"], 1,
        "only the outcome is in the day: {document}"
    );
    assert_eq!(
        document["calls"]["mesh"],
        json!({ "calls": 1, "failed": 0 }),
        "the door crossed the boundary from the started half: {document}"
    );
    assert_eq!(document["journal"], true);
}
#[tokio::test]
async fn journal_day_refusals_name_the_rule_and_never_the_value() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-journal-day-refusals");
    for (arguments, expected, forbidden) in [
        (
            json!({ "day_start_ms": 5_000, "day_end_ms": 5_000 }),
            "`day_end_ms` must be after `day_start_ms`",
            Some("5000"),
        ),
        (
            json!({ "day_start_ms": 0, "day_end_ms": 27 * 3_600_000 }),
            "no more than 26 hours apart",
            Some("27"),
        ),
        (
            json!({ "day_start_ms": 1_000, "day_end_ms": 2_000, "limit": 5 }),
            "it takes `day_start_ms` and `day_end_ms`",
            Some("limit"),
        ),
        (
            json!({ "day_start_ms": 1_000 }),
            "`day_end_ms` is the moment after the range",
            None,
        ),
    ] {
        let reply = tools_call(&server, "journal.day", arguments).await;
        let text = reply["error"]["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| text_of(&reply).to_owned());
        assert!(
            text.contains(expected),
            "the refusal names the rule {expected:?}: {text}"
        );
        if let Some(forbidden) = forbidden {
            assert!(
                !text.contains(forbidden),
                "the refusal does not echo the caller's `{forbidden}`: {text}"
            );
        }
    }
}
#[tokio::test]
async fn journal_day_without_a_journal_answers_zeroes() {
    let (server, _config, _dir) = console_server("mcp-journal-day-no-journal");
    let document = day_of(&server, 1_000, 2_000).await;
    assert_eq!(document["journal"], false);
    assert_eq!(document["scanned"], 0);
    assert_eq!(
        document["calls"]["loopback"],
        json!({ "calls": 0, "failed": 0 })
    );
    assert_eq!(document["day_start_ms"], 1_000);
    assert_eq!(document["day_end_ms"], 2_000);
}
#[tokio::test]
async fn a_handle_acknowledges_a_sequence_only_for_a_call_the_journal_holds() {
    let (server, _config, bus, _dir) = journaled_server("mcp-ack-sequence");
    let (reply, seq) = server
        .handle_acknowledged(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Caller::Owner,
        )
        .await;
    assert!(reply["result"]["tools"].is_array(), "{reply}");
    assert_eq!(
        seq, None,
        "an exchange that is not a call has no outcome half"
    );

    let (reply, seq) = server
        .handle_acknowledged(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "host.facts", "arguments": {} }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let seq = seq.expect("a completed call names its journal position");
    let finished = journal_of(&bus)
        .into_iter()
        .find(|event| event.kind == "call.finished")
        .map(|event| event.seq);
    assert_eq!(Some(seq), finished, "the seq is the outcome half's own");

    let (server, _config, _dir) = console_server("mcp-ack-no-journal");
    let (reply, seq) = server
        .handle_acknowledged(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "host.facts", "arguments": {} }
            }),
            Caller::Owner,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(
        seq, None,
        "a process with no journal has no position to name"
    );
}
#[tokio::test]
async fn a_device_without_a_journal_records_no_call_event() {
    let (server, _config, _dir) = console_server("mcp-call-no-journal");
    let reply = tools_call(&server, "host.facts", json!({})).await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    // Nothing to assert on the journal: the point is that the call path never panics or needs
    // one. The audit still records the pair of lines.
}
