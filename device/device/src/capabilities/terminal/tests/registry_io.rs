//! The registry I/O tests: write, read, the waiting reads and resize.

use super::*;

#[tokio::test]
async fn a_line_ending_written_to_a_unix_pty_runs_the_command() {
    let fixture = Fixture::new("pty-line-endings");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");

    fixture
        .registry
        .write(&id, b"echo SUMMRISE$((6*7))\n")
        .await
        .expect("the command is written");
    let text = read_until(&fixture.registry, &id, "SUMMRISE42").await;
    assert!(
        text.contains("SUMMRISE42"),
        "a bare LF runs the command on a Unix pty: {text:?}"
    );

    fixture
        .registry
        .write(&id, b"echo CRLF$((6*7))\r\n")
        .await
        .expect("the command is written");
    let text = read_until(&fixture.registry, &id, "CRLF42").await;
    assert!(
        text.contains("CRLF42"),
        "a CRLF still runs the command on a Unix pty: {text:?}"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn a_long_poll_wakes_when_new_output_arrives() {
    let fixture = Fixture::new("pty-long-poll");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    fixture
        .registry
        .write(&id, b"echo READY\n")
        .await
        .expect("the first command is written");
    let _ = read_until(&fixture.registry, &id, "READY").await;
    let cursor = fixture
        .registry
        .read(&id, 0)
        .expect("the session reads")
        .cursor;

    let writer = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        fixture
            .registry
            .write(&id, b"echo WAKE\n")
            .await
            .expect("the second command is written");
    };
    let read = fixture
        .registry
        .read_wait(&id, cursor, Duration::from_secs(2));
    let (answer, ()) = tokio::join!(read, writer);
    let answer = answer.expect("the read returns");
    // The prompt can trail the marker, so the first wake may carry it rather than WAKE; what
    // this test pins is that the read parked and returned new output promptly, not empty after
    // the full two seconds.
    assert!(
        !answer.data.is_empty(),
        "the wait returned the new output: {:?}",
        String::from_utf8_lossy(&answer.data)
    );
    assert!(answer.cursor > cursor);
}

#[tokio::test]
async fn a_read_waits_for_the_feed_without_holding_the_registry() {
    let fixture = Fixture::with_limits(
        "read-lock-scope",
        Limits {
            buffer_bytes: 256 * 1024,
            ..Limits::default()
        },
    );
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    // The read stamps the session's idle clock when it starts; a different value names the
    // moment it is past the registry lock.
    fixture.advance(4_000);
    let output = {
        let sessions = lock(&fixture.registry.sessions);
        Arc::clone(&sessions.get(&id).expect("the session is live").output)
    };
    // A large retained tail, as a flooded feed leaves it.
    {
        let mut output = lock(&output);
        output.push(&vec![b'x'; 200 * 1024]);
    }
    let start = lock(&output).ring.earliest();
    let held = lock(&output);
    std::thread::scope(|scope| {
        let registry = &fixture.registry;
        let read_id = id.clone();
        let (started_tx, started) = std::sync::mpsc::channel();
        let (done_tx, done) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = started_tx.send(());
            let answer = registry.read(&read_id, start);
            // The receiver is dropped if an assertion above fails; the read still returns.
            let _ = done_tx.send(answer);
        });
        started.recv().expect("the read thread started");

        let mut parked = false;
        let mut registry_free = true;
        let mut blocked = 0;
        for _ in 0..1_000 {
            match registry.sessions.try_lock() {
                Ok(sessions) => {
                    blocked = 0;
                    if sessions
                        .get(&id)
                        .is_some_and(|session| session.last_active_ms == 5_000)
                    {
                        parked = true;
                        break;
                    }
                    drop(sessions);
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    blocked += 1;
                    if blocked > 200 {
                        // Two hundred milliseconds is far longer than any chunk append; a
                        // sustained hold is the lock order this test exists to forbid.
                        registry_free = false;
                        break;
                    }
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    panic!("the registry lock is poisoned")
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            registry_free,
            "a read waiting for the feed held the registry, so every other terminal call waits too"
        );
        assert!(
            parked,
            "the read reached the ring lock (the session's activity was stamped)"
        );

        // Releasing the feed's chunk lets the parked read finish. It copies the retained tail
        // and returns; it does not wait for the line to produce more output.
        drop(held);
        let answer = done
            .recv_timeout(Duration::from_secs(5))
            .expect("the parked read returns once the feed releases its chunk");
        let answer = answer.expect("the retained ring reads");
        assert!(
            answer.data.len() >= 200 * 1024,
            "the read copied the large retained tail: {} bytes",
            answer.data.len()
        );
        assert_eq!(
            answer.cursor - start,
            answer.data.len() as u64,
            "the cursor advances by exactly the bytes the answer carried"
        );
    });
}

#[tokio::test]
async fn a_limited_read_pages_the_ring_and_a_read_without_a_limit_returns_it_whole() {
    let fixture = Fixture::new("read-pages");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    // `PAGE-END-42` is computed by the shell, so the pty's echo of the command (which carries
    // `PAGE-END-%s` and `$((6*7))`) cannot satisfy the wait; the trailing sleep keeps the
    // prompt out of the ring while the pages are read.
    fixture
        .registry
        .write(
            &id,
            b"i=0; while [ $i -lt 4000 ]; do printf 'PAGE-%04d\\n' \"$i\"; i=$((i+1)); done; printf 'PAGE-END-%s\\n' \"$((6*7))\"; sleep 30\n",
        )
        .await
        .expect("the print command is written");
    let _ = read_until(&fixture.registry, &id, "PAGE-END-42").await;
    let whole = fixture
        .registry
        .read(&id, 0)
        .expect("the retained ring reads");
    assert!(
        whole.data.len() > 40_000,
        "the ring holds the whole print: {} bytes",
        whole.data.len()
    );
    let start = whole.cursor - whole.data.len() as u64;

    let mut cursor = start;
    let mut paged = Vec::new();
    loop {
        let page = fixture
            .registry
            .read_with_limit(&id, cursor, Some(4_096))
            .expect("a page reads");
        assert!(
            page.data.len() <= 4_096,
            "a page is capped: {} bytes",
            page.data.len()
        );
        assert_eq!(
            page.cursor,
            cursor + page.data.len() as u64,
            "the page's cursor advances by its bytes"
        );
        if page.data.is_empty() {
            break;
        }
        paged.extend_from_slice(&page.data);
        cursor = page.cursor;
    }
    assert_eq!(
        paged, whole.data,
        "the pages are exactly the whole ring, oldest first"
    );
    assert_eq!(cursor, whole.cursor, "paging ends at the stream end");

    // No limit is unchanged: `read_with_limit(.., None)` and `read` both answer the whole
    // retained tail with the stream-end cursor.
    let unlimited = fixture
        .registry
        .read_with_limit(&id, start, None)
        .expect("a no-limit read");
    assert_eq!(unlimited.data, whole.data, "no limit is the whole tail");
    assert_eq!(unlimited.cursor, whole.cursor);
    let plain = fixture
        .registry
        .read(&id, start)
        .expect("read is the no-limit form");
    assert_eq!(plain.data, whole.data);
    assert_eq!(plain.cursor, whole.cursor);
}

#[tokio::test]
async fn a_limited_read_still_refuses_a_cursor_the_ring_dropped() {
    let fixture = Fixture::new("read-too-old");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    fixture
        .registry
        .write(
            &id,
            b"yes | head -c 1200000; printf 'BIG-END-%s\\n' \"$((6*7))\"; sleep 30\n",
        )
        .await
        .expect("the flood command is written");
    read_until_after_drop(&fixture.registry, &id, "BIG-END-42").await;

    let refused = fixture.registry.read_with_limit(&id, 0, Some(4_096));
    let earliest = match refused {
        Err(PtyError::CursorTooOld {
            cursor: 0,
            earliest,
        }) => earliest,
        other => panic!(
            "a dropped cursor is refused with the earliest retained cursor, limit or not: {other:?}"
        ),
    };
    assert!(
        earliest > 0,
        "the ring dropped the beginning of a 1.2 MB stream"
    );
    let page = fixture
        .registry
        .read_with_limit(&id, earliest, Some(4_096))
        .expect("the retained start reads");
    assert_eq!(page.data.len(), 4_096);
    assert_eq!(page.cursor, earliest + 4_096);

    // The long-poll form refuses identically before it would ever park.
    let waited = fixture
        .registry
        .read_wait_with_limit(&id, 0, Duration::from_secs(2), Some(4_096))
        .await;
    assert!(
        matches!(
            waited,
            Err(PtyError::CursorTooOld {
                cursor: 0,
                earliest: refused_at
            }) if refused_at == earliest
        ),
        "a long poll with a limit is the same refusal: {waited:?}"
    );
}

#[tokio::test]
async fn a_shell_answers_a_marker_and_the_cursor_resumes() {
    let fixture = Fixture::new("pty-round-trip");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    let info = &fixture.registry.list()[0];
    assert_eq!(info.shell, "/bin/sh");
    assert_eq!(info.kind, Kind::Pty, "the list names the session's kind");
    assert_eq!(
        info.started_at_ms, 1_000,
        "the list names when the session started"
    );

    // The command's text does not contain its output (`SUMMRISE$((6*7))`), so the marker proves
    // the shell executed it rather than the PTY echoing it. The prompt is not part of the marker.
    fixture
        .registry
        .write(&id, b"echo SUMMRISE$((6*7))\n")
        .await
        .expect("the command is written");
    let text = read_until(&fixture.registry, &id, "SUMMRISE42").await;
    assert!(
        text.contains("SUMMRISE42"),
        "the shell's output is the session's output: {text:?}"
    );

    // The cursor is a resume token: reading from an old cursor returns the retained tail again,
    // and reading from the newest cursor returns nothing new.
    let all = fixture
        .registry
        .read(&id, 0)
        .expect("the retained output is readable from the start");
    assert!(String::from_utf8_lossy(&all.data).contains("SUMMRISE42"));
    let end = all.cursor;
    let empty = fixture.registry.read(&id, end).expect("a caught-up read");
    assert!(empty.data.is_empty());
    assert_eq!(empty.cursor, end);

    fixture
        .registry
        .resize(&id, 40, 120)
        .await
        .expect("a live session resizes");
    assert_eq!(fixture.registry.list()[0].rows, 40);
    assert_eq!(fixture.registry.list()[0].cols, 120);

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");

    assert!(matches!(
        fixture.registry.read(&id, end),
        Err(PtyError::UnknownSession { .. })
    ));
    assert!(matches!(
        fixture.registry.write(&id, b"x").await,
        Err(PtyError::UnknownSession { .. })
    ));
    assert!(matches!(
        fixture.registry.resize(&id, 20, 20).await,
        Err(PtyError::UnknownSession { .. })
    ));
    assert!(matches!(
        fixture.registry.close(&id).await,
        Err(PtyError::UnknownSession { .. })
    ));
    assert!(
        fixture.registry.list().is_empty(),
        "a closed session is not listed"
    );
}

#[tokio::test]
async fn a_natural_exit_reports_the_code_and_keeps_the_output() {
    let fixture = Fixture::new("pty-natural-exit-facts");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    let live = fixture.registry.read(&id, 0).expect("a live session reads");
    assert!(live.alive, "a session that is running says so");
    assert_eq!(live.end.exit_code, None, "a running child has no exit code");

    fixture
        .registry
        .write(&id, b"echo BYE-SESSION-END\nexit 7\n")
        .await
        .expect("the marker and the exit are written");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ended = fixture
        .registry
        .read(&id, 0)
        .expect("the session reads while it ends");
    while ended.alive && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        ended = fixture
            .registry
            .read(&id, 0)
            .expect("the ended session still reads");
    }
    assert!(!ended.alive, "the reader saw the shell exit");
    let printed = String::from_utf8_lossy(&ended.data);
    assert!(
        printed.contains("BYE-SESSION-END"),
        "the retained output outlives the shell: {printed:?}"
    );
    assert_eq!(
        ended.end.exit_code,
        Some(7),
        "the child's own exit code is reported"
    );

    let second = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a second shell starts");
    let running = fixture
        .registry
        .read(&second, 0)
        .expect("the running session reads");
    assert!(running.alive, "a session that is still running says alive");
    assert_eq!(
        running.end.exit_code, None,
        "a live session does not borrow the ended one's code"
    );
}

#[tokio::test]
async fn a_signal_death_is_reported_as_a_signal() {
    let fixture = Fixture::new("pty-signal-exit-facts");
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");

    fixture
        .registry
        .write(&id, b"kill -KILL $$\n")
        .await
        .expect("the signal is sent to the shell");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ended = fixture
        .registry
        .read(&id, 0)
        .expect("the session reads while it ends");
    while ended.alive && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        ended = fixture
            .registry
            .read(&id, 0)
            .expect("the ended session still reads");
    }
    assert!(!ended.alive, "the reader saw the shell die");
    assert_eq!(
        ended.end.exit_code, None,
        "a signal death is not an exit code, and the crate's synthetic 1 must not be reported"
    );
    assert!(
        ended.end.signal.is_some(),
        "the signal that ended the child is reported: {:?}",
        ended.end.signal
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_write_to_a_stopped_shell_is_bounded_without_wedging_the_registry() {
    let fixture = Fixture::with_limits(
        "pty-write-timeout",
        Limits {
            write_timeout_ms: 250,
            ..Limits::default()
        },
    );
    let id = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty {
                shell: Some("/bin/sh"),
            },
            24,
            80,
        )
        .await
        .expect("a shell starts");
    let pid = fixture.registry.list()[0].pid.expect("the child has a pid");
    kill(Pid::from_raw(pid as i32), Signal::SIGSTOP).expect("the shell is stopped");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let state = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .expect("the stopped child's stat is readable");
    let state = state
        .rsplit_once(')')
        .expect("a stat line has a comm")
        .1
        .split_whitespace()
        .next()
        .expect("a stat line has a state");
    assert_eq!(state, "T", "the shell is stopped before the write");

    // The stopped shell may absorb the 1 MiB through the PTY's buffered input path before the
    // bound, or the bound may fire first. Both outcomes satisfy the capability; what must never
    // happen is a call that hangs, so the whole pair is wrapped in a wall-clock deadline.
    let payload = vec![b'x'; MAX_INPUT_BYTES];
    let started = Instant::now();
    // `join!` polls the first future far enough to take the gate and spawn its blocking task,
    // then polls the second, which either fails fast or follows a first write that already
    // finished.
    let pair = tokio::time::timeout(Duration::from_secs(6), async {
        let first = fixture.registry.write(&id, &payload);
        let second = fixture.registry.write(&id, b"y");
        tokio::join!(first, second)
    })
    .await
    .expect("a stalled write must return, not hang");
    let (first, second) = pair;
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "the call is bounded, not tied to the shell's throughput: {:?}",
        started.elapsed()
    );

    match first {
        Ok(written) => assert_eq!(
            written, MAX_INPUT_BYTES,
            "a completed write reports every byte it accepted"
        ),
        Err(PtyError::WriteTimeout {
            id: timed_out,
            timeout_ms,
        }) => {
            assert_eq!(timed_out, id.as_str(), "the timeout names the session");
            assert_eq!(timeout_ms, 250, "the timeout reports the configured bound");
        }
        Err(other) => panic!(
            "a stopped shell must either absorb the write or return the typed timeout: {other}"
        ),
    }
    match second {
        Ok(written) => assert_eq!(written, 1, "the second write followed the first"),
        Err(PtyError::WriteBusy { id: busy }) => {
            assert_eq!(busy, id.as_str(), "the busy refusal names the session");
        }
        Err(other) => panic!("the second write must be bounded, not hang: {other}"),
    }

    // The registry is still usable while a blocking task is parked: its map lock is not the
    // writer's lock.
    assert_eq!(fixture.registry.list().len(), 1);

    // Resume the shell so any parked task can finish, then close the session.
    kill(Pid::from_raw(pid as i32), Signal::SIGCONT).expect("the shell resumes");
    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}
