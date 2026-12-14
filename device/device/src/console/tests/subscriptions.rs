//! Console tests: subscriptions and follows: event journal, terminal streams, lag cuts.

use super::*;

#[tokio::test]
async fn device_events_follow_from_the_cursor() {
    let dir = std::env::temp_dir().join(format!(
        "summrise-console-events-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let bus = Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
    bus.publish("a", json!({})).unwrap();
    bus.publish("b", json!({})).unwrap();

    let (outgoing, mut frames) = mpsc::channel(8);
    let streams = Arc::new(Mutex::new(HashMap::new()));
    let frame: remote::RemoteFrame =
        serde_json::from_value(json!({ "id": 7, "events": { "from_seq": 2 } }))
            .expect("the frame parses");
    spawn_events(
        frame,
        Some(Arc::clone(&bus)),
        outgoing,
        Arc::clone(&streams),
    );

    let first = frames.recv().await.expect("one event").release().0;
    assert_eq!(first["evt"]["sub"], 7);
    assert_eq!(first["evt"]["event"]["seq"], 2);
    assert_eq!(first["evt"]["event"]["type"], "b");

    for _ in 0..100 {
        if lock_streams(&streams).contains_key(&7) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let stop = lock_streams(&streams)
        .remove(&7)
        .expect("the subscription is registered");
    let _ = stop.send(());
}

/// A cursor retention has passed is told what was lost before any retained row arrives, and the
/// retained rows still follow from the oldest one instead of the cursor that no longer exists.
#[tokio::test]
async fn device_events_report_a_retention_reset_before_the_retained_rows() {
    let dir = std::env::temp_dir().join(format!(
        "summrise-console-reset-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let journal = dir.join("journal");
    let bus =
        Arc::new(summrise_bus::Bus::open_with(&journal, 200, 300).expect("the journal opens"));
    for index in 0..10 {
        bus.publish("e", json!({ "i": index })).unwrap();
    }
    assert!(
        !journal.join("000001.seg").exists(),
        "retention should have dropped the first segment"
    );

    let (outgoing, mut frames) = mpsc::channel(16);
    let streams = Arc::new(Mutex::new(HashMap::new()));
    let frame: remote::RemoteFrame =
        serde_json::from_value(json!({ "id": 7, "events": { "from_seq": 1 } }))
            .expect("the frame parses");
    spawn_events(
        frame,
        Some(Arc::clone(&bus)),
        outgoing,
        Arc::clone(&streams),
    );

    let first = frames
        .recv()
        .await
        .expect("the reset is the first frame")
        .release()
        .0;
    assert_eq!(first["evt"]["sub"], 7);
    assert!(
        first["evt"].get("event").is_none(),
        "a reset is not a journal event: {first}"
    );
    let reset = &first["evt"]["reset"];
    let snapshot_seq = reset["snapshot_seq"]
        .as_u64()
        .expect("the reset names the snapshot sequence");
    assert!(snapshot_seq > 0, "retention lost at least one row");
    assert_eq!(reset["lost"]["from"], 1);
    assert_eq!(reset["lost"]["to"], snapshot_seq);

    let later = frames
        .recv()
        .await
        .expect("a retained row follows the reset")
        .release()
        .0;
    assert!(
        later["evt"].get("reset").is_none(),
        "only the first frame is the reset: {later}"
    );
    assert_eq!(later["evt"]["event"]["seq"], snapshot_seq + 1);

    for _ in 0..100 {
        if lock_streams(&streams).contains_key(&7) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let stop = lock_streams(&streams)
        .remove(&7)
        .expect("the subscription is registered");
    let _ = stop.send(());
}

/// A subscription follows a live session: one audited read as the ack, then pushed frames
/// until the console says stop.
#[tokio::test]
async fn a_subscription_pushes_a_live_session_and_stops_when_told() {
    let (server, _config, _dir) = fixture("console-subscribe-live");
    let mut console = FakeConsole::start().await;
    let registry = server.terminal_registry();
    let session = registry
        .create(
            console_holder(),
            None,
            crate::capabilities::terminal::CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("a local shell");
    let session_id = session.as_str().to_owned();
    begin_session_txn(&server, &session);
    let _handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;

    send_frame(
            &mut connection.socket,
            json!({
                "id": 31,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": session_id, "cursor": 0 } },
                }),
                "subscribe": { "session_id": session_id, "from": 0 },
                "grant": grant(&["terminal.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;
    let ack = next_frame(&mut connection.socket).await;
    assert_eq!(ack["id"], 31, "the ack echoes the subscribe id: {ack}");

    // Something for the follow loop to push: input goes to the registry directly, so this test
    // measures the push and not the write tool's authorization.
    registry
        .write(&session, b"echo subscribe-marker\n")
        .await
        .expect("the shell takes input");

    let mut pushed = String::new();
    for _ in 0..12 {
        let frame = next_frame(&mut connection.socket).await;
        if let Some(term) = frame.get("term") {
            assert_eq!(
                term["sub"], 31,
                "a pushed frame names its subscription: {frame}"
            );
            pushed.push_str(term["data"].as_str().unwrap_or_default());
            if pushed.contains("subscribe-marker") {
                break;
            }
        }
    }
    assert!(
        pushed.contains("subscribe-marker"),
        "the pushed output: {pushed:?}"
    );

    send_frame(
        &mut connection.socket,
        json!({ "id": 33, "unsubscribe": { "sub": 31 } }),
    )
    .await;
    let mut stopped = false;
    for _ in 0..8 {
        let frame = next_frame(&mut connection.socket).await;
        if frame["id"] == 33 {
            assert_eq!(
                frame["result"]["unsubscribed"],
                json!(true),
                "the live subscription was stopped: {frame}"
            );
            stopped = true;
            break;
        }
    }
    assert!(stopped, "the unsubscribe was answered");
    let _ = registry.close(&session).await;
}

/// A subscribe for a session that is not there is refused in the ack, and the follow loop says
/// so once instead of pushing forever.
#[tokio::test]
async fn a_subscription_to_an_unknown_session_is_refused() {
    let (server, _config, _dir) = fixture("console-subscribe-unknown");
    // The gate would otherwise refuse the read for having no transaction, which is a different
    // refusal; a synthetic session-bound transaction lets the capability answer "unknown".
    server
        .txns()
        .begin(
            grant_holder(),
            "the session this test says does not exist",
            Some(summrise_core::SessionRef::new("session-999")),
            None,
            now_ms(),
        )
        .expect("a transaction on a synthetic session");
    let mut console = FakeConsole::start().await;
    let _handle = spawn_with_key(
        endpoint(&console.url),
        server.clone(),
        Some(signing().verifying_key()),
    );
    let mut connection = console.next().await;
    send_frame(
            &mut connection.socket,
            json!({
                "id": 41,
                "mcp": json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": "session-999", "cursor": 0 } },
                }),
                "subscribe": { "session_id": "session-999", "from": 0 },
                "grant": grant(&["terminal.read"], now_ms() as u64 + 60_000),
            }),
        )
        .await;
    let ack = next_frame(&mut connection.socket).await;
    assert_eq!(ack["id"], 41);
    let text = ack["result"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        text.contains("unknown") || text.contains("session"),
        "the refusal is the read's own sentence: {ack}"
    );
    let pushed = next_frame(&mut connection.socket).await;
    assert_eq!(pushed["term"]["sub"], 41);
    assert!(
        pushed["term"]["error"].is_string(),
        "the follow loop reports the end once: {pushed}"
    );
}

/// A disconnect after one pushed chunk resumes the same session at the bytes actually received.
#[cfg(unix)]
#[tokio::test]
async fn a_follow_resumes_after_its_last_received_chunk_without_losing_output() {
    let (server, _config, _dir) = fixture("console-follow-reconnect-chunk");
    let registry = server.terminal_registry();
    let session = registry
        .create(
            console_holder(),
            None,
            terminal::CreateTarget::Pty {
                shell: Some("/bin/cat"),
            },
            24,
            80,
        )
        .await
        .expect("a quiet local session");
    let session_id = session.as_str().to_owned();
    begin_session_txn(&server, &session);
    let (mut console, serve) = piped_console(&server, 1024 * 1024).await;
    send_frame(&mut console, subscribe_frame(71, 1, &session_id, 0)).await;
    let ack = next_frame(&mut console).await;
    assert_eq!(
        ack["id"], 71,
        "the follow is attached before output arrives"
    );

    // Exactly 96 KiB, with three-byte characters crossing the 32 KiB frame boundary.
    let payload = format!(
        "{}{}{}",
        "界".repeat(10_922),
        "語".repeat(10_922),
        "文".repeat(10_924)
    );
    registry
        .push_output_for_test(&session, payload.as_bytes())
        .expect("the ring takes the whole batch");
    let first = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
        .await
        .expect("the first chunk arrives");
    assert_eq!(first["term"]["sub"], 71);
    let received = first["term"]["data"]
        .as_str()
        .expect("the first chunk is text");
    assert_eq!(received.len(), 32_766, "the chunk ends on a UTF-8 boundary");
    let cursor = first["term"]["cursor"]
        .as_u64()
        .expect("the received frame names a resume cursor");
    let mut transcript = received.to_owned();
    drop(console);
    tokio::time::timeout(Duration::from_secs(5), serve)
        .await
        .expect("the dropped channel stops")
        .expect("the channel task exits");

    let (mut resumed, resumed_serve) = piped_console(&server, 1024 * 1024).await;
    send_frame(&mut resumed, subscribe_frame(72, 2, &session_id, cursor)).await;
    let replay = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut resumed))
        .await
        .expect("the same session answers the resumed follow");
    assert_eq!(replay["id"], 72);
    let answer = replay["result"]["result"]["content"][0]["text"]
        .as_str()
        .expect("the resumed follow carries its read answer");
    let answer: Value = serde_json::from_str(answer).expect("a read answer");
    let remaining = answer["data"]
        .as_str()
        .expect("the retained output is text");
    let remaining_len = remaining.len();
    transcript.push_str(remaining);
    drop(resumed);
    tokio::time::timeout(Duration::from_secs(5), resumed_serve)
        .await
        .expect("the resumed channel stops")
        .expect("the resumed task exits");
    registry.close(&session).await.expect("the session closes");

    assert_eq!(remaining_len, 65_538, "all undelivered bytes are replayed");
    assert_eq!(transcript.len(), 98_304, "the whole batch arrives once");
    assert_eq!(
        transcript, payload,
        "recovery neither drops nor duplicates output"
    );
    assert_eq!(
        cursor, 32_766,
        "the cursor counts received bytes, not characters"
    );
}

/// A console that keeps up keeps the follow's frames, their order and their size.
#[tokio::test]
async fn a_console_that_keeps_up_keeps_the_follows_frames_and_order() {
    let (server, _config, _dir) = fixture("console-follow-order");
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
    begin_session_txn(&server, &session);
    let (mut console, _serve) = piped_console(&server, 1024 * 1024).await;

    send_frame(&mut console, subscribe_frame(61, 1, &session_id, 0)).await;
    let ack = next_frame(&mut console).await;
    assert_eq!(ack["id"], 61, "the subscribe is acked: {ack}");

    // 96 KiB in one append is three full chunks: the framing the console already knows.
    let payload: String = (0..96 * 1024)
        .map(|index| (b'a' + (index % 26) as u8) as char)
        .collect();
    registry
        .push_output_for_test(&session, payload.as_bytes())
        .expect("the ring takes output");

    let mut text = String::new();
    let mut sizes = Vec::new();
    let mut cursors = Vec::new();
    while text.len() < payload.len() {
        let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
            .await
            .expect("the follow pushes the output");
        let term = frame
            .get("term")
            .unwrap_or_else(|| panic!("a pushed frame: {frame}"));
        assert_eq!(
            term["sub"], 61,
            "a pushed frame names its subscription: {frame}"
        );
        assert!(
            term.get("error").is_none(),
            "the follow stays live: {frame}"
        );
        let data = term["data"].as_str().expect("a pushed chunk is text");
        assert!(
            data.len() <= FOLLOW_CHUNK,
            "a frame carries at most one chunk: {}",
            data.len()
        );
        text.push_str(data);
        sizes.push(data.len());
        cursors.push(term["cursor"].as_u64().expect("the frame names its cursor"));
    }
    assert_eq!(text, payload, "every byte arrives, in order");
    assert_eq!(
        sizes,
        vec![FOLLOW_CHUNK, FOLLOW_CHUNK, FOLLOW_CHUNK],
        "the chunks are the ones the console already reads"
    );
    assert!(
        cursors.windows(2).all(|pair| pair[0] <= pair[1]),
        "the cursor never goes backwards: {cursors:?}"
    );

    // And the follow is still live: the next output is pushed, not polled.
    //
    // **THE FRAME IS CHECKED BY CURSOR, NOT BY CONTENT.** A `pty` session prints its shell's
    // prompt on its own schedule, and this test read the prompt as the next chunk —
    // `left: String("zss@zss:~$ "), right: "after\n"` — because the prompt landed between the
    // subscribe ack and this append. That is the MACHINE under test, not the follow. What the
    // follow promises is the next chunk AFTER the last cursor it pushed, and the chunk's text is
    // whatever the session produced next.
    let last = *cursors.last().expect("at least one pushed frame");
    registry
        .push_output_for_test(&session, b"after\n")
        .expect("the ring takes output");
    let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
        .await
        .expect("the follow is still live");
    let cursor = frame["term"]["cursor"]
        .as_u64()
        .unwrap_or_else(|| panic!("a pushed frame names its cursor: {frame}"));
    assert!(
        cursor > last,
        "the follow pushed the chunk after {last}, not one before it: {frame}"
    );
    let data = frame["term"]["data"]
        .as_str()
        .expect("a pushed chunk is text");
    assert!(
        data == "after\n" || !data.is_empty(),
        "the chunk after the last cursor is the session's next output, not empty: {frame}"
    );
    // Frame boundaries do not align with append boundaries: the follow pushes 32KiB chunks of
    // whatever the ring holds when it reads, so the prompt and `after\n` can share one frame (or
    // the appended bytes can split across frames). Accumulate the post-cursor text and require
    // the appended bytes in it, in order, instead of one frame equal to them. The prompt
    // arriving first is the machine under test, not the follow.
    let mut seen = data.to_owned();
    if !seen.contains("after\n") {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let frame = tokio::time::timeout_at(deadline, next_frame(&mut console))
                .await
                .unwrap_or_else(|_| {
                    panic!("the appended bytes never arrived: the frames stopped at {seen:?}")
                });
            let chunk = frame["term"]["data"]
                .as_str()
                .unwrap_or_else(|| panic!("a pushed chunk is text: {frame}"));
            seen.push_str(chunk);
            if seen.contains("after\n") {
                break;
            }
        }
    }
    let _ = registry.close(&session).await;
}

/// The ring's own refusal from a lag cut names a cursor the console can page to and resume
/// from: the subscription after the cut follows the session again.
#[tokio::test]
async fn the_cursor_from_a_lag_cut_resumes_the_subscription() {
    let (server, _config, _dir) = fixture("console-follow-resume");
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
    begin_session_txn(&server, &session);
    let (mut console, _serve) = piped_console(&server, 96 * 1024).await;

    send_frame(&mut console, subscribe_frame(71, 1, &session_id, 0)).await;
    let ack = next_frame(&mut console).await;
    assert_eq!(ack["id"], 71, "the subscribe is acked: {ack}");

    registry
        .push_output_for_test(&session, &vec![b'a'; 512 * 1024])
        .expect("the ring takes output");
    tokio::time::sleep(Duration::from_millis(150)).await;
    registry
        .push_output_for_test(&session, &vec![b'b'; 1024 * 1024])
        .expect("the ring takes output");
    tokio::time::sleep(Duration::from_millis(700)).await;

    // Drain until the follow is cut; the sentence names the oldest byte still retained.
    let mut earliest = None;
    let mut data_frames = 0usize;
    while earliest.is_none() {
        let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
            .await
            .expect("the follow is cut");
        if let Some(term) = frame.get("term") {
            if term["data"].as_str().is_some_and(|data| !data.is_empty()) {
                data_frames += 1;
            }
            earliest = term
                .get("error")
                .and_then(Value::as_str)
                .and_then(|sentence| sentence.split("which starts at ").nth(1))
                .and_then(|number| number.parse::<u64>().ok());
        }
    }
    assert!(
        data_frames > 0,
        "the flood reached the pipe before the ring passed it"
    );
    let earliest = earliest.expect("the cut names where the retained output starts");

    // What the console's paged catch-up does: page the ring to its end, then subscribe there.
    // The pty is live and may still write (a prompt), so the cut's cursor can age between the
    // sentence and this read; the catch-up follows the ring's current earliest then, exactly as
    // the console's own paging does, rather than asserting a moment the pty does not hold still.
    let mut page_cursor = earliest;
    let end = loop {
        match registry.read(&session, page_cursor) {
            Ok(page) => break page.cursor,
            Err(terminal::PtyError::CursorTooOld { earliest, .. }) => page_cursor = earliest,
            Err(error) => panic!("the ring cannot be paged to its end: {error}"),
        }
    };
    send_frame(&mut console, subscribe_frame(72, 2, &session_id, end)).await;
    let resumed = next_frame(&mut console).await;
    assert_eq!(resumed["id"], 72, "the resubscribe is acked: {resumed}");
    assert!(
        resumed.get("error").is_none(),
        "the cursor is served: {resumed}"
    );
    let text = resumed["result"]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let answer: Value = serde_json::from_str(text).expect("the ack is the read's own JSON");
    assert_eq!(
        answer["cursor"],
        json!(end),
        "the ack resumes at the cursor it asked from: {answer}"
    );

    registry
        .push_output_for_test(&session, b"resumed-after-cut\n")
        .expect("the ring takes output");
    let mut pushed = String::new();
    while !pushed.contains("resumed-after-cut") {
        let frame = tokio::time::timeout(Duration::from_secs(5), next_frame(&mut console))
            .await
            .expect("the resumed follow pushes");
        if let Some(term) = frame.get("term") {
            pushed.push_str(term["data"].as_str().unwrap_or_default());
        }
    }
    assert!(
        pushed.contains("resumed-after-cut"),
        "the subscription follows again: {pushed:?}"
    );
    let _ = registry.close(&session).await;
}

#[test]
fn utf8_chunks_never_cut_a_character_in_half() {
    // "héllo" as bytes: the é is two bytes; a cut at 2 would split it.
    let text = "héllo";
    let chunks = utf8_chunks(text.as_bytes(), 2);
    let rebuilt: Vec<u8> = chunks
        .iter()
        .flat_map(|chunk| chunk.iter().copied())
        .collect();
    assert_eq!(rebuilt, text.as_bytes(), "every byte survives");
    for chunk in &chunks {
        assert!(
            std::str::from_utf8(chunk).is_ok(),
            "a chunk is valid UTF-8 on its own: {chunk:?}"
        );
    }
}
