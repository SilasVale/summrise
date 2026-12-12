//! Console tests: the serve loop: host report, in-flight bound, busy answers, reconnect.

use super::*;

/// The channel coming back is the machine's wake, and the console is what tells the checker.
///
/// The unit tests prove the guard; this proves the wire from the socket to it: a connection the
/// console accepted asks for exactly one check, without waiting for a frame.
#[tokio::test]
async fn a_console_connection_asks_the_update_checker() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let (server, _config, _dir) = fixture("console-wake");
    let probes = Arc::new(AtomicUsize::new(0));
    let checker = crate::update_check::test_checker(server.store().clone(), Arc::clone(&probes));
    let server = server.with_update_check(Some(checker));
    let mut console = FakeConsole::start().await;
    let _handle = spawn_with_key(
        endpoint(&console.url),
        server,
        Some(signing().verifying_key()),
    );
    let _connection = console.next().await;

    tokio::time::timeout(Duration::from_secs(5), async {
        while probes.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the accepted channel is a wake");
    assert_eq!(probes.load(Ordering::SeqCst), 1);
}

/// A slow tool is one call, not the whole channel.
///
/// On 2026-10-27 an `scp` through `runs.exec` ran 420 s on 14rjcr8, and the serial loop let every
/// later frame wait behind it: the console recorded 504 for `host.facts`, `terminal.list` and the
/// run itself while the device was alive and answering nothing. The second call here must answer
/// while the first still runs.
#[tokio::test]
async fn a_slow_call_does_not_hold_the_channel() {
    let (server, config, _dir) = fixture("console-concurrent");
    // The run is the frame's work, and a grant works inside a session: the frame rides that
    // session's transaction on the call, which names no session of its own.
    let txn = begin_frame_session(&server).await;
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    // The fixture may already have audited calls of its own; only a call id that is new
    // after the two frames below can be this test's fast call.
    let audited_before: Vec<u64> = audit_lines(&config)
        .iter()
        .filter_map(|line| line["id"].as_u64())
        .collect();

    // Four seconds, whichever platform: long enough that a serial channel cannot answer the
    // second frame before the first ends, short enough for a test suite.
    #[cfg(windows)]
    let slow = json!({ "command": "cmd", "args": ["/C", "ping", "-n", "5", "127.0.0.1"] });
    #[cfg(not(windows))]
    let slow = json!({ "command": "sleep", "args": ["4"] });

    let mut slow_arguments = slow;
    slow_arguments["timeout_ms"] = json!(10_000);
    slow_arguments["txn"] = json!(txn);
    send_frame(
        &mut connection.socket,
        json!({
            "id": 7,
            "mcp": json!({
                "jsonrpc": "2.0",
                "id": 70,
                "method": "tools/call",
                "params": { "name": "runs.exec", "arguments": slow_arguments },
            }),
            "grant": grant_allowing(&["runs.exec"], now_ms() as u64 + 60_000, true),
        }),
    )
    .await;
    send_frame(
        &mut connection.socket,
        json!({
            "id": 8,
            "mcp": state_call(71),
            "grant": grant(&["state.get"], now_ms() as u64 + 60_000),
        }),
    )
    .await;

    // The fast call is synchronised on its audit lines, not on a wall clock: the begin line
    // names the call id and the end line is appended before the answer is queued. The caps
    // are deadlock guards, not latency assertions (the sibling busy test states the same
    // rule). A serialized channel is still caught: the first frame read below would then be
    // the slow answer, not the fast one.
    const DECISION_CAP: Duration = Duration::from_secs(60);
    const ANSWER_CAP: Duration = Duration::from_secs(30);
    let fast = wait_for_audit(
        &config,
        DECISION_CAP,
        "the fast call's begin line",
        |line| {
            line["event"] == "begin"
                && line["tool"] == "state.get"
                && line["id"]
                    .as_u64()
                    .is_some_and(|id| !audited_before.contains(&id))
        },
    )
    .await;
    let fast_id = fast["id"].clone();
    wait_for_audit(&config, DECISION_CAP, "the fast call's end line", |line| {
        line["event"] == "end" && line["id"] == fast_id
    })
    .await;

    let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut connection.socket))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the fast answer was not on the socket within {ANSWER_CAP:?} after its audit end"
            )
        });
    assert_eq!(answer["id"], 8, "the fast call answers first: {answer}");
    let slow_answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut connection.socket))
        .await
        .unwrap_or_else(|_| {
            panic!("the slow answer was not on the socket within {ANSWER_CAP:?} after the fast one")
        });
    assert_eq!(
        slow_answer["id"], 7,
        "the slow call answers when it ends: {slow_answer}"
    );
    handle.abort();
}

/// A full channel answers "the device is busy" instead of parking the frame for ever.
///
/// With all sixteen permits held, a fast tool's frame used to wait for one to be released —
/// indistinguishable to the console from a frame the device accepted and dropped, and past the
/// console's own 30 s wait a timeout instead of a reason. The answer must be the transport's
/// error envelope, with its audit begin and end; once a permit is free the same frame runs.
///
/// The wait is event-driven, not a wall-clock bet: `audit_refused` appends the begin and end
/// audit lines before the answer is queued, so the test polls for the `busy` end line and only
/// then reads the answer frame. The caps (120 s for the decision, 30 s for the socket read) are
/// deadlock guards, not latency assertions — under a loaded runner the old 7 s budget left only
/// 2 s for the 5 s producer timer plus audit I/O, scheduling and socket handoff, which made
/// this test flake even though the busy path was still running. `IN_FLIGHT_WAIT` itself stays a
/// product constant and is untouched.
///
/// Mutation proof: with the acquire unbounded again no `busy` end line is ever audited, so the
/// decision cap elapses instead of the answer assertions running.
#[tokio::test]
async fn a_full_channel_answers_busy_instead_of_parking_the_frame() {
    let (server, config, _dir) = fixture("console-in-flight-busy");
    // Hold all sixteen permits before the socket opens. A real saturation would be sixteen
    // parked calls, but then the fixture's own session output would decide when a permit
    // frees, and this test would be measuring timing rather than a bound.
    let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
    let held = Arc::clone(&in_flight)
        .acquire_many_owned(MAX_IN_FLIGHT_FRAMES as u32)
        .await
        .expect("every permit is free in a fresh channel");
    let (mut console, serve) = piped_console_with(&server, 1024 * 1024, in_flight).await;

    send_frame(
        &mut console,
        json!({
            "id": 300,
            "mcp": state_call(2_000),
            "grant": grant_once(&["state.get"], "b900"),
        }),
    )
    .await;
    // audit_refused writes the begin and end lines before the answer is queued, so the busy
    // end line is the signal that the decision was made. The generous cap only guards against
    // a deadlock; a normal run still takes about IN_FLIGHT_WAIT. Never stop polling on a
    // different error_kind: a grant-refusal regression must fail by cap, not an early exit.
    const BUSY_DECISION_CAP: Duration = Duration::from_secs(120);
    const ANSWER_CAP: Duration = Duration::from_secs(30);
    tokio::time::timeout(BUSY_DECISION_CAP, async {
        loop {
            if audit_lines(&config)
                .iter()
                .any(|line| line["event"] == "end" && line["error_kind"] == "busy")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("a full channel audits a busy decision instead of parking the frame");
    let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut console))
        .await
        .expect("the busy decision is answered on the socket");
    assert_eq!(answer["id"], 300, "{answer}");
    assert_eq!(
        answer["error"]["error"]["code"],
        json!(DEVICE_BUSY_CODE),
        "busy is its own code, not a grant refusal: {answer}"
    );
    assert_eq!(
        answer["error"]["error"]["message"],
        json!(DEVICE_BUSY_MESSAGE),
        "the client reads the sentence, not a timeout: {answer}"
    );

    // The refusal is a call with its end, as every answer is: the console's timeline must show
    // this request was answered, and why.
    let lines = audit_lines(&config);
    let begin = lines
        .iter()
        .find(|line| line["event"] == "begin" && line["tool"] == "state.get")
        .unwrap_or_else(|| panic!("the busy frame has a begin line: {lines:?}"));
    assert_eq!(begin["decision"], "deny");
    let id = begin["id"].as_u64().expect("the call id");
    let end = lines
        .iter()
        .find(|line| line["event"] == "end" && line["id"] == json!(id))
        .unwrap_or_else(|| panic!("the busy frame has its end line: {lines:?}"));
    assert_eq!(end["ok"], false);
    assert_eq!(end["error_kind"], "busy");

    // The normal path is untouched: once a permit is free the same frame runs and answers as
    // the transport always did.
    drop(held);
    send_frame(
        &mut console,
        json!({
            "id": 301,
            "mcp": state_call(2_001),
            "grant": grant_once(&["state.get"], "b901"),
        }),
    )
    .await;
    let answer = tokio::time::timeout(ANSWER_CAP, next_frame(&mut console))
        .await
        .expect("a frame that gets a permit runs");
    assert_eq!(answer["id"], 301, "{answer}");
    assert_eq!(answer["result"]["id"], 2_001, "{answer}");
    serve.abort();
}

/// The spent-once contract at the loop level: the first host tick after a channel loss carries
/// the measured `channel_gap_ms`, and a later tick on the same channel carries none. This pins
/// the production `last_channel_activity.take()` at the successful send site (line 792); the
/// L1 host.rs "once" test only spends its own local `claim`, so it stays green if that line is
/// deleted. A virtual clock fires the 60 s host interval without a real minute of waiting.
#[tokio::test]
async fn the_spent_gap_is_not_replayed_on_a_later_host_tick() {
    let (server, _config, _dir) = fixture("console-channel-gap-spend-once");
    let (device_side, test_side) = tokio::io::duplex(64 * 1024);
    tokio::time::pause();

    // Simulate the state a reconnect starts from: the socket dropped 41 minutes ago, so the
    // loss instant production stamps at line 958 is this far in the past. The gap is derived
    // from `Instant::elapsed` at read time, never stored, so a past instant is the whole input.
    let lost_at = std::time::Instant::now() - Duration::from_secs(41 * 60);
    let mut last_channel_activity = Some(lost_at);

    let endpoint = endpoint("ws://pipe");
    let server = server.clone();
    let _serve = tokio::spawn(async move {
        let socket = WebSocketStream::from_raw_socket(device_side, Role::Server, None).await;
        serve_with_in_flight(
            socket,
            &endpoint,
            &server,
            None,
            Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES)),
            &mut last_channel_activity,
        )
        .await
    });
    let mut console = WebSocketStream::from_raw_socket(test_side, Role::Client, None).await;

    // First tick fires on the interval's first poll: the reconnect frame carries the gap.
    let first = next_wire_frame(&mut console).await;
    assert!(first.get("host").is_some(), "it is a host report: {first}");
    let gap = first
        .get("channel_gap_ms")
        .expect("the first tick after the loss carries a gap: {first}");
    assert!(
        gap.as_u64().unwrap_or(0) >= 2_460_000,
        "the gap is the 41-minute loss: {first}"
    );

    // Advance one full host period. A spent gap must not come back on this later tick.
    tokio::time::advance(Duration::from_secs(60)).await;
    let later = next_wire_frame(&mut console).await;
    assert!(
        later.get("host").is_some(),
        "the later tick is a host report: {later}"
    );
    assert!(
        later.get("channel_gap_ms").is_none(),
        "a spent gap is not replayed on a later host tick: {later}"
    );
}

/// The serve loop's stream seam, end to end.
///
/// A stream opened by the production `console_entry::stream_open` over a real socket is fed by
/// inbound `entry_stream` frames through `deliver_stream`: one delivery per frame, a frame
/// carrying both members is still delivered once (the stream route answers first), a pure
/// reply never reaches it, the terminal frame ends it, and a late frame for the same id is
/// dropped without a panic.
///
/// Ignored by default: `console_entry::LINK` is process-global and the serve loop installs it
/// as its socket opens, so another console test opening a connection would replace this one's
/// link mid-test. Run it alone:
///   cargo test -p summrise-device console::tests::a_stream_frame_over_the_serve_loop \
///       --offline -j 2 -- --ignored --test-threads=1
#[tokio::test]
#[ignore = "manual: process-global console_entry::LINK: run with --ignored --test-threads=1"]
async fn a_stream_frame_over_the_serve_loop_reaches_its_source_once() {
    use crate::entry::stream::StreamSource;
    use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

    let (server, _config, _dir) = fixture("console-serve-loop-stream");
    let mut console = FakeConsole::start().await;
    let _handle = spawn_with_key(
        endpoint(&console.url),
        server,
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    // The serve loop installs the process link as its socket opens, and the connection is
    // handed to the test just before that task runs: retry the open until the link is there.
    // A refused open writes nothing, so a retry cannot leave a half-registered stream.
    let call = EntryCall::new(
        ENTRY_OP_STREAM_REQUEST,
        json!({
            "schema": "entry.request.v1",
            "method": "GET",
            "route": "events.stream",
            "path": "/events",
            "query": null,
            "headers": {},
            "body_b64": null,
            "assertion": "a".repeat(32),
            "entry_device": "0".repeat(64),
            "request_id": "1".repeat(32),
        }),
    );
    let mut source = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match crate::console_entry::stream_open(call.clone()).await {
                Ok(source) => return source,
                Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .expect("the serve loop installs its entry link");

    // The open frame is written by the serve loop itself: read it off the socket for the id.
    let opened = next_frame(&mut connection.socket).await;
    assert_eq!(opened["entry"]["op"], ENTRY_OP_STREAM_REQUEST);
    let id = opened["id"]
        .as_u64()
        .expect("the open frame carries its id");

    // One chunk frame reaches the source as its decoded bytes.
    send_frame(
        &mut connection.socket,
        json!({
            "id": id,
            "entry_stream": { "v": 1, "kind": "chunk", "seq": 0, "body_b64": "aGk=" },
        }),
    )
    .await;
    let chunk = tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
        .await
        .expect("the chunk reaches its source")
        .expect("the stream is open")
        .expect("the chunk decodes");
    assert_eq!(&*chunk, &b"hi"[..]);

    // A frame carrying both members is delivered once: the stream route answers first, so the
    // reply half never runs, and the source sees exactly one more chunk.
    send_frame(
        &mut connection.socket,
        json!({
            "id": id,
            "entry_stream": { "v": 1, "kind": "chunk", "seq": 1, "body_b64": "aGk=" },
            "entry_reply": { "v": 1, "status": 200, "body": {} },
        }),
    )
    .await;
    let chunk = tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
        .await
        .expect("the double-member frame reaches its source once")
        .expect("the stream is open")
        .expect("the chunk decodes");
    assert_eq!(&*chunk, &b"hi"[..]);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), source.next_chunk())
            .await
            .is_err(),
        "the reply half is never delivered a second time"
    );

    // A pure reply is consumed by `deliver_reply` and never reaches the stream.
    send_frame(
        &mut connection.socket,
        json!({ "id": 9_999, "entry_reply": { "v": 1, "status": 200, "body": {} } }),
    )
    .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), source.next_chunk())
            .await
            .is_err(),
        "a pure reply is not a stream frame"
    );

    // The terminal frame ends the source cleanly.
    send_frame(
        &mut connection.socket,
        json!({ "id": id, "entry_stream": { "v": 1, "kind": "end", "seq": 2 } }),
    )
    .await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), source.next_chunk())
            .await
            .expect("the end reaches its source"),
        None
    );

    // A late frame for the ended id finds no registration: it is dropped and the source stays
    // closed (never a delivered chunk) instead of panicking the serve loop.
    send_frame(
        &mut connection.socket,
        json!({
            "id": id,
            "entry_stream": { "v": 1, "kind": "chunk", "seq": 3, "body_b64": "aGk=" },
        }),
    )
    .await;
    assert!(
        matches!(
            tokio::time::timeout(Duration::from_secs(5), source.next_chunk()).await,
            Ok(Some(Err(())))
        ),
        "a late frame is dropped and the closed source reports the broken link"
    );
}

/// A lagging console cannot make a follow queue output ahead of another call's answer, and a
/// follow it has left behind the ring is cut with the ring's own sentence.
///
/// Measured on 9VH (0.3.282) after a >1 MiB pty flood: a quiet pty's `terminal.read` held the
/// MCP call 45 s while `terminal.list` answered in 3 s. The read's own wait is bounded, so the
/// answers were stuck in one outbound queue behind the flood's pushed frames. Here the pipe
/// holds three chunks, so a fourth write waits exactly as a console that stopped reading does;
/// the tool call is sent while it waits, and the ring then moves past the frame the writer is
/// holding.
#[tokio::test]
async fn a_lagging_console_does_not_hold_another_calls_answer() {
    let (server, _config, _dir) = fixture("console-follow-lag");
    let registry = server.terminal_registry();
    let session = registry
        .create(
            console_holder(),
            None,
            terminal::CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("a local shell");
    let session_id = session.as_str().to_owned();
    let (mut console, _serve) = piped_console(&server, 96 * 1024).await;

    send_frame(&mut console, subscribe_frame(51, 1, &session_id, 0)).await;
    let ack = next_frame(&mut console).await;
    assert_eq!(ack["id"], 51, "the subscribe is acked: {ack}");

    // One read's worth of flood: the follow hands it over a frame at a time, and the pipe
    // holds three 32 KiB frames before the writer has to wait.
    registry
        .push_output_for_test(&session, &vec![b'a'; 512 * 1024])
        .expect("the ring takes output");
    tokio::time::sleep(Duration::from_millis(150)).await;

    // A call whose answer must not queue behind the flood. It cannot even be read until the
    // writer takes the frame it is waiting on.
    send_frame(
        &mut console,
        json!({
            "id": 52,
            "mcp": json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "terminal.list", "arguments": {} },
            }),
            "grant": grant_once(&["terminal.list"], "a52"),
        }),
    )
    .await;

    // The ring moves past the frame the writer is holding: the console is out of the window
    // now, so no later frame can catch it up. The follow must say so and stop.
    registry
        .push_output_for_test(&session, &vec![b'b'; 1024 * 1024])
        .expect("the ring takes output");
    tokio::time::sleep(Duration::from_millis(700)).await;

    let mut seen = 0usize;
    let mut data_frames = 0usize;
    let mut answer_at = None;
    let mut cut_at = None;
    let mut cut = String::new();
    while seen < 24 && (answer_at.is_none() || cut_at.is_none()) {
        let Ok(frame) =
            tokio::time::timeout(Duration::from_secs(2), next_frame(&mut console)).await
        else {
            break;
        };
        seen += 1;
        if frame["id"] == 52 {
            answer_at = Some(seen);
        }
        if let Some(term) = frame.get("term") {
            if term["data"].as_str().is_some_and(|data| !data.is_empty()) {
                data_frames += 1;
            }
            if let Some(sentence) = term["error"].as_str() {
                cut = sentence.to_owned();
                cut_at = Some(seen);
            }
        }
    }
    assert!(
        data_frames > 0,
        "the flood's frames were in front of the answer, not skipped: {seen} frames"
    );
    assert!(
        cut_at.is_some(),
        "the follow was cut once the ring passed its frame: {cut:?}"
    );
    assert!(
        cut.contains("older than the retained output"),
        "the cut is the ring's own sentence, the one the console's paged catch-up reads: {cut}"
    );
    assert!(
        answer_at.is_some(),
        "the tool answer arrived within the first {seen} frames"
    );
    assert!(
        answer_at.expect("the answer arrived") <= 8,
        "the answer queued behind the flood: frame {answer_at:?} of {seen}"
    );
    let _ = registry.close(&session).await;
}

#[tokio::test]
async fn the_client_reconnects_after_a_dropped_socket() {
    let (server, _config, _dir) = fixture("console-reconnect");
    let mut console = FakeConsole::start().await;
    let handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );

    let first = console.next().await;
    assert_eq!(
        first.uri,
        format!("/devices/{}/channel", device_id()),
        "the first connection is the channel"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), console.next())
            .await
            .is_err(),
        "the link keeps one connection at a time"
    );

    drop(first);
    let second = tokio::time::timeout(Duration::from_secs(3), console.next())
        .await
        .expect("the device reconnects within the backoff");
    let path = second.uri.split('?').next().unwrap_or_default();
    assert_eq!(
        path,
        format!("/devices/{}/channel", device_id()),
        "the reconnect dials the same channel"
    );
    // And it carries the story of the drop: the console can only learn why a channel died from the
    // attempt that comes after it.
    assert!(
        second.uri.contains("a=1") && second.uri.contains("e="),
        "the reconnect says how the last attempt ended: {}",
        second.uri
    );
    handle.abort();
}

// ---- P3-2: the channel-open read verifies and pins a stored credential ----
