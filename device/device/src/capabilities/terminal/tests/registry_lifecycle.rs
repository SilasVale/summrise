//! The registry lifecycle tests: create, goals, close, list, sweep, reconcile and Drop.

use super::*;

#[tokio::test]
async fn a_session_publishes_opened_and_closed() {
    let fixture = Fixture::new("publish");
    let bus =
        Arc::new(summrise_bus::Bus::open(fixture._dir.join("journal")).expect("the journal opens"));
    fixture.registry.attach_bus(Arc::clone(&bus));

    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let opened = subscription.next().await.expect("session.opened");
    assert_eq!(opened.kind, "session.opened");
    assert_eq!(opened.payload["id"], id.as_str());

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
    let closed = subscription.next().await.expect("session.closed");
    assert_eq!(closed.kind, "session.closed");
    assert_eq!(closed.payload["id"], id.as_str());
}

#[tokio::test]
async fn close_with_txn_aborts_once_frees_the_slot_and_audits_the_owner() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-abort");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    let aborted = fixture
        .registry
        .close_with_txn(&id)
        .await
        .expect("the session closes");

    assert_eq!(aborted, Some(txn.id().clone()));
    let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
    assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
    assert_eq!(ended.reason(), Some("the terminal session closed"));
    assert_eq!(fixture.txns.working_count(), 0);
    assert!(
        fixture.registry.list().is_empty(),
        "the terminal slot is free"
    );
    assert!(fixture.saved_sessions().is_empty(), "the state row is gone");
    assert!(fixture.registry.close_with_txn(&id).await.is_err());

    let rows = fixture.audit_rows();
    assert_eq!(
        rows.len(),
        2,
        "exactly one owner abort pair exists: {rows:?}"
    );
    let begin = rows
        .iter()
        .find(|row| row["event"] == "begin" && row["tool"] == "txn.abort")
        .expect("the owner abort authorization is audited");
    assert_eq!(begin["decision"], "allow");
    assert_eq!(begin["transport"], "panel");
    assert_eq!(begin["txn"], txn.id().as_str());
    assert_eq!(begin["args"], "reason=the terminal session closed");
    let end = rows
        .iter()
        .find(|row| row["event"] == "end" && row["id"] == begin["id"])
        .expect("the owner abort end is audited");
    assert_eq!(end["outcome"], "aborted");
    assert_eq!(end["txn"], txn.id().as_str());
}

#[tokio::test]
async fn close_with_txn_without_a_transaction_returns_none_and_writes_no_audit() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-no-txn");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");

    assert_eq!(
        fixture.registry.close_with_txn(&id).await.expect("close"),
        None
    );
    assert!(fixture.registry.close_with_txn(&id).await.is_err());
    assert!(!fixture._dir.join("data").join("events.jsonl").exists());
}

#[tokio::test]
async fn idle_sweep_spares_operator_held_sessions() {
    let limits = Limits {
        idle_timeout_ms: 50,
        ..Limits::default()
    };
    let fixture = Fixture::with_limits("terminal-sweep-panel", limits);
    let held = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the held session opens");
    // A handed-over task's terminal session is held by the operator (`panel`).
    assert!(fixture.registry.set_holder(&held, &Holder::panel()));
    let idle = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the idle AI session opens");
    fixture.advance(50);

    fixture.registry.sweep_idle().await;

    let live: Vec<SessionId> = fixture
        .registry
        .list()
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert!(
        live.contains(&held),
        "an operator-held session is not idle-swept"
    );
    assert!(
        !live.contains(&idle),
        "an idle AI session is still swept"
    );
}

#[tokio::test]
async fn idle_sweep_aborts_the_expired_session_transaction_once() {
    let limits = Limits {
        idle_timeout_ms: 50,
        ..Limits::default()
    };
    let fixture = Fixture::with_limits("terminal-sweep-abort", limits);
    fixture
        .registry
        .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);
    fixture.advance(50);

    fixture.registry.sweep_idle().await;
    fixture.registry.sweep_idle().await;

    let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
    assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
    assert_eq!(ended.reason(), Some("the terminal session closed"));
    assert_eq!(fixture.txns.working_count(), 0);
    assert!(fixture.registry.list().is_empty());
    assert!(fixture.saved_sessions().is_empty());
    assert_eq!(
        fixture.audit_rows().len(),
        2,
        "the second sweep cannot abort twice"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_close_and_sweep_remove_one_session_and_end_its_transaction_once() {
    let limits = Limits {
        idle_timeout_ms: 1,
        ..Limits::default()
    };
    let fixture = Fixture::with_limits("terminal-close-sweep-race", limits);
    fixture
        .registry
        .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);
    fixture.advance(1);

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let close = Fixture::close_at_barrier(
        Arc::clone(&fixture.registry),
        id.clone(),
        Arc::clone(&barrier),
    );
    let sweep_registry = Arc::clone(&fixture.registry);
    let sweep = tokio::spawn(async move {
        barrier.wait().await;
        sweep_registry.sweep_idle().await;
    });
    let (closed, swept) = tokio::join!(close, sweep);
    swept.expect("the sweep task returns");
    match closed.expect("the close task returns") {
        Ok(Some(aborted)) => assert_eq!(aborted, *txn.id(), "close won the removal race"),
        Err(PtyError::UnknownSession { .. }) => {}
        other => panic!("close returns its txn or unknown after racing sweep: {other:?}"),
    }

    assert!(
        fixture.registry.list().is_empty(),
        "the session slot is free"
    );
    assert!(fixture.saved_sessions().is_empty(), "the state row is gone");
    assert!(matches!(
        fixture.registry.close_with_txn(&id).await,
        Err(PtyError::UnknownSession { .. })
    ));
    let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
    assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
    assert_eq!(ended.reason(), Some("the terminal session closed"));
    assert_eq!(fixture.txns.working_count(), 0);
    assert_eq!(
        fixture.txns.retained_count(),
        1,
        "exactly one ending is retained"
    );
    assert_eq!(
        fixture.audit_rows().len(),
        2,
        "exactly one owner abort pair exists"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_close_and_author_end_have_exactly_one_winner() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-author-race");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let close = Fixture::close_at_barrier(
        Arc::clone(&fixture.registry),
        id.clone(),
        Arc::clone(&barrier),
    );
    let txns = Arc::clone(&fixture.txns);
    let author_txn = txn.id().clone();
    let author = tokio::spawn(async move {
        barrier.wait().await;
        txns.end(
            &author_txn,
            &holder(),
            summrise_core::TxnState::Committed,
            None,
            None,
            2_000,
        )
    });
    let (closed, authored) = tokio::join!(close, author);
    let closed = closed.expect("the close task returns");
    let authored = authored.expect("the author task returns");

    let close_won = matches!(&closed, Ok(Some(_)));
    let author_won = authored.is_ok();
    assert_ne!(close_won, author_won, "exactly one ending wins");
    match closed {
        Ok(Some(aborted)) => assert_eq!(aborted, *txn.id()),
        Ok(None) => assert!(author_won, "only an author win makes close report no abort"),
        Err(error) => panic!("close still owns the session removal: {error:?}"),
    }

    let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
    if close_won {
        assert_eq!(ended.state(), summrise_core::TxnState::Aborted);
        assert_eq!(ended.reason(), Some("the terminal session closed"));
    } else {
        assert_eq!(ended.state(), summrise_core::TxnState::Committed);
    }
    assert_eq!(fixture.txns.working_count(), 0);
    assert_eq!(
        fixture.txns.retained_count(),
        1,
        "exactly one ending is retained"
    );
    assert!(
        fixture.registry.list().is_empty(),
        "the terminal slot is free"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_close_and_idle_reaper_have_exactly_one_winner() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-reaper-race");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let close = Fixture::close_at_barrier(
        Arc::clone(&fixture.registry),
        id.clone(),
        Arc::clone(&barrier),
    );
    let txns = Arc::clone(&fixture.txns);
    let reaper = tokio::spawn(async move {
        barrier.wait().await;
        txns.expire_idle(1_000, 2_000, "the transaction was idle for 24 hours")
    });
    let (closed, reaped) = tokio::join!(close, reaper);
    let closed = closed.expect("the close task returns");
    let reaped = reaped.expect("the reaper task returns");

    let close_won = matches!(&closed, Ok(Some(_)));
    let reaper_won = reaped.len() == 1;
    assert_ne!(close_won, reaper_won, "exactly one ending wins");
    match closed {
        Ok(Some(aborted)) => assert_eq!(aborted, *txn.id()),
        Ok(None) => assert!(reaper_won, "only a reaper win makes close report no abort"),
        Err(error) => panic!("close still owns the session removal: {error:?}"),
    }

    let ended = fixture.txns.get(txn.id()).expect("the receipt is retained");
    assert!(matches!(ended.state(), summrise_core::TxnState::Aborted));
    assert_eq!(
        ended.reason(),
        Some(if close_won {
            "the terminal session closed"
        } else {
            "the transaction was idle for 24 hours"
        })
    );
    assert_eq!(fixture.txns.working_count(), 0);
    assert_eq!(
        fixture.txns.retained_count(),
        1,
        "exactly one ending is retained"
    );
    assert!(
        fixture.registry.list().is_empty(),
        "the terminal slot is free"
    );
}

#[tokio::test]
async fn terminal_close_audit_failure_does_not_prevent_cleanup() {
    let fixture = Fixture::new("terminal-close-audit-blocked");
    fs::write(fixture._dir.join("blocked"), b"a file, not a directory")
        .expect("the audit path is blocked");
    let audit = Arc::new(crate::mcp::Audit::new(&fixture._dir.join("blocked")));
    fixture
        .registry
        .attach_txn_cleanup(Arc::clone(&fixture.txns), audit);
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    assert_eq!(
        fixture.registry.close_with_txn(&id).await.expect("close"),
        Some(txn.id().clone())
    );
    assert_eq!(
        fixture.txns.get(txn.id()).map(|record| record.state()),
        Some(summrise_core::TxnState::Aborted)
    );
    assert_eq!(fixture.txns.working_count(), 0);
    assert!(fixture.registry.list().is_empty());
}

#[tokio::test]
async fn terminal_close_releases_terminal_locks_before_aborting_the_transaction() {
    let fixture = Fixture::with_txn_cleanup("terminal-close-lock-order");
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);

    // `begin_with_goal` holds the transaction registry lock while its synchronous goal callback
    // runs. Park that callback, then close: a correct close removes the session and releases the
    // state/session locks before it waits for this transaction lock.
    let txns = Arc::clone(&fixture.txns);
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _ = txns.begin_with_goal(
            holder(),
            "hold the transaction registry lock",
            None,
            2_000,
            || -> Result<Option<summrise_core::Goal>, std::convert::Infallible> {
                let _ = locked_tx.send(());
                release_rx
                    .recv()
                    .expect("the test releases the transaction lock");
                Ok(None)
            },
        );
    });
    locked_rx.recv().expect("the transaction lock is held");

    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let (removed, locks_free, aborted) = std::thread::scope(|scope| {
        scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the close thread has a runtime");
            let result = runtime.block_on(fixture.registry.close_with_txn(&id));
            let _ = done_tx.send(result);
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let removed = loop {
            if fixture.registry.list().is_empty() {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let locks_free = loop {
            if fixture.state_lock.try_lock().is_ok() && fixture.registry.sessions.try_lock().is_ok()
            {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(1));
        };

        // Always release the registry lock, including when an assertion above will fail, so a
        // regression reports its lock-order violation instead of hanging the test process.
        let _ = release_tx.send(());
        let aborted = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the close thread returns")
            .expect("close");
        (removed, locks_free, aborted)
    });
    blocker.join().expect("the lock holder exits");

    assert!(
        removed,
        "close waited for the transaction lock before removing the session"
    );
    assert!(
        locks_free,
        "close held a terminal lock while waiting for the transaction lock"
    );
    assert_eq!(aborted, Some(txn.id().clone()));
}

#[tokio::test]
async fn idle_sweep_releases_terminal_locks_before_aborting_the_transaction() {
    let limits = Limits {
        idle_timeout_ms: 1,
        ..Limits::default()
    };
    let fixture = Fixture::with_limits("terminal-sweep-lock-order", limits);
    fixture
        .registry
        .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
    let id = fixture
        .registry
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the session opens");
    let txn = fixture.begin_session_txn(&id);
    fixture.advance(1);

    let txns = Arc::clone(&fixture.txns);
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _ = txns.begin_with_goal(
            holder(),
            "hold the transaction registry lock",
            None,
            2_000,
            || -> Result<Option<summrise_core::Goal>, std::convert::Infallible> {
                let _ = locked_tx.send(());
                release_rx
                    .recv()
                    .expect("the test releases the transaction lock");
                Ok(None)
            },
        );
    });
    locked_rx.recv().expect("the transaction lock is held");

    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let (removed, locks_free) = std::thread::scope(|scope| {
        scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the sweep thread has a runtime");
            runtime.block_on(fixture.registry.sweep_idle());
            let _ = done_tx.send(());
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let removed = loop {
            if fixture.registry.list().is_empty() {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let locks_free = loop {
            if fixture.state_lock.try_lock().is_ok() && fixture.registry.sessions.try_lock().is_ok()
            {
                break true;
            }
            if Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(1));
        };

        let _ = release_tx.send(());
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the sweep thread returns");
        (removed, locks_free)
    });
    blocker.join().expect("the lock holder exits");

    assert!(
        removed,
        "sweep waited for the transaction lock before removing the session"
    );
    assert!(
        locks_free,
        "sweep held a terminal lock while waiting for the transaction lock"
    );
    assert_eq!(
        fixture.txns.get(txn.id()).map(|record| record.state()),
        Some(summrise_core::TxnState::Aborted)
    );
}

#[tokio::test]
async fn service_with_terminal_attaches_the_live_transaction_registry_to_close_cleanup() {
    let fixture = Fixture::new("terminal-close-service-wiring");
    let config = crate::config::Config {
        install: fixture._dir.join("install"),
        data: fixture._dir.join("data"),
        port: 0,
        token_file: fixture._dir.join("token"),
        files_root: fixture._dir.join("workspace"),
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let audit = Arc::new(crate::mcp::Audit::new(&config.data));
    let plugins = Arc::new(crate::plugins::host::PluginHost::load(&config.data));
    let (_service, terminal, _browser, txns, _runs, _server) = crate::mcp::service_with_terminal(
        &config,
        Limits::default(),
        audit,
        None,
        crate::restart::none(),
        plugins,
        None,
        "terminal-service-test",
    );
    let id = terminal
        .create(holder(), None, CreateTarget::Pty { shell: None }, 24, 80)
        .await
        .expect("the service's terminal opens");
    let txn = txns
        .begin(
            holder(),
            "work through the real service wiring",
            Some(summrise_core::SessionRef::new(id.as_str())),
            None,
            1_000,
        )
        .expect("the service's transaction begins");

    let body = call(
        &terminal,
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
    .expect("the service's capability closes the session");
    let answer: Value = serde_json::from_str(&body).expect("the close answer is JSON");

    assert_eq!(answer["txn_aborted"], txn.id().as_str());
    assert_eq!(
        txns.get(txn.id()).map(|record| record.state()),
        Some(summrise_core::TxnState::Aborted),
        "the service attached the same registry its MCP calls use"
    );
}

#[tokio::test]
async fn a_session_records_the_goal_its_creator_declared() {
    let fixture = Fixture::new("session-goal");
    let creator = a_holder(HolderKind::Token, Some("srm_a"));
    fixture.advance(40);

    let id = fixture
        .registry
        .create(
            creator.clone(),
            Some("ship the spine"),
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the session opens");

    assert_eq!(
        fixture.registry.holder_of(&id),
        Some(creator.clone()),
        "the session records the door that opened it"
    );
    let goal = fixture.registry.goal_of(&id).expect("the goal is recorded");
    assert_eq!(goal.text(), "ship the spine");
    assert_eq!(
        goal.by(),
        &creator,
        "the goal's author is the caller that declared it"
    );
    assert_eq!(goal.at_ms(), 1_040, "the device's clock stamps the claim");

    let listed = fixture.registry.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].holder, creator);
    assert_eq!(
        listed[0].goal.as_ref().map(Goal::text),
        Some("ship the spine"),
        "the list answers the goal beside its holder"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn the_goal_is_written_by_its_creator_or_an_owner_door() {
    let fixture = Fixture::new("session-goal-author");
    let creator = a_holder(HolderKind::Token, Some("srm_a"));
    let id = fixture
        .registry
        .create(
            creator.clone(),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the session opens");

    let mine = fixture
        .registry
        .set_goal(&id, Some("keep the parser honest"), &creator, 20)
        .expect("the creator writes its own goal")
        .expect("a goal was set");
    assert_eq!(mine.by(), &creator);

    for owner in [
        a_holder(HolderKind::Install, None),
        a_holder(HolderKind::Panel, None),
    ] {
        let written = fixture
            .registry
            .set_goal(&id, Some("the owner's sentence"), &owner, 21)
            .expect("an Owner door writes the goal")
            .expect("a goal was set");
        assert_eq!(written.by(), &owner, "the author is the door that wrote it");
    }

    for other in [
        a_holder(HolderKind::Token, Some("srm_b")),
        a_holder(HolderKind::Console, Some("operator")),
        a_holder(HolderKind::Grant, None),
        a_holder(HolderKind::Mesh, None),
    ] {
        assert!(
            matches!(
                fixture.registry.set_goal(&id, Some("not mine"), &other, 22),
                Err(PtyError::NotGoalWriter { .. })
            ),
            "{:?} is neither the creator nor an Owner door",
            other.kind
        );
    }
    assert_eq!(
        fixture
            .registry
            .goal_of(&id)
            .map(|goal| goal.text().to_owned()),
        Some("the owner's sentence".to_owned()),
        "a refused write leaves the recorded goal untouched"
    );

    let unknown = SessionId::parse("session-99").expect("a well-formed id");
    assert!(matches!(
        fixture
            .registry
            .set_goal(&unknown, Some("nowhere"), &creator, 23),
        Err(PtyError::UnknownSession { .. })
    ));

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn a_goal_that_is_not_one_sentence_is_refused() {
    let fixture = Fixture::new("session-goal-bounds");
    let creator = a_holder(HolderKind::Token, Some("srm_a"));
    let id = fixture
        .registry
        .create(
            creator.clone(),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the session opens");

    let too_long = "x".repeat(GOAL_MAX_CHARS + 1);
    for text in ["", "   ", "a\nb", too_long.as_str()] {
        assert!(
            matches!(
                fixture.registry.set_goal(&id, Some(text), &creator, 20),
                Err(PtyError::Goal(_))
            ),
            "{text:?} is not one sentence"
        );
    }
    assert!(
        fixture.registry.goal_of(&id).is_none(),
        "a refused goal writes nothing"
    );

    for text in ["", "a\nb", too_long.as_str()] {
        assert!(
            matches!(
                fixture
                    .registry
                    .create(
                        creator.clone(),
                        Some(text),
                        CreateTarget::Pty { shell: None },
                        24,
                        80,
                    )
                    .await,
                Err(PtyError::Goal(_))
            ),
            "{text:?} is refused before a session is opened"
        );
    }
    assert_eq!(
        fixture.registry.list().len(),
        1,
        "a refused goal opens no second session"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn the_goal_clears_to_absence() {
    let fixture = Fixture::new("session-goal-clear");
    let creator = a_holder(HolderKind::Console, Some("operator"));
    let id = fixture
        .registry
        .create(
            creator.clone(),
            Some("first sentence"),
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the session opens");

    let cleared = fixture
        .registry
        .set_goal(&id, None, &creator, 30)
        .expect("the creator clears its own goal");
    assert!(
        cleared.is_none(),
        "clearing answers absence, not a sentence"
    );
    assert!(fixture.registry.goal_of(&id).is_none());
    assert!(fixture.registry.list()[0].goal.is_none());
    assert_eq!(
        fixture.registry.holder_of(&id),
        Some(creator),
        "clearing the goal does not touch the holder"
    );

    assert!(
        fixture
            .registry
            .set_goal(&id, None, &a_holder(HolderKind::Panel, None), 31)
            .expect("an Owner door may clear an absent goal")
            .is_none(),
        "clearing an absent goal is a successful no-op"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn the_list_reports_the_kind_and_the_creation_time() {
    let fixture = Fixture::new("pty-list-shape");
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

    // Activity moves the idle clock but not the creation time: the list's started_at_ms is the
    // moment the session was made, not the moment it was last used.
    fixture.advance(7_000);
    fixture.registry.read(&id, 0).expect("a live session reads");

    let info = &fixture.registry.list()[0];
    assert_eq!(info.id, id);
    assert_eq!(info.kind, Kind::Pty);
    assert_eq!(
        info.started_at_ms, 1_000,
        "reading a session does not move its creation time"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
}

#[tokio::test]
async fn the_seventeenth_live_session_is_refused() {
    let fixture = Fixture::new("pty-cap");
    let mut created = Vec::new();
    for index in 0..MAX_SESSIONS {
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
            .unwrap_or_else(|error| panic!("session {index}: {error}"));
        created.push(id);
    }
    assert_eq!(fixture.registry.list().len(), MAX_SESSIONS);

    let refused = fixture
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
        .expect_err("the cap is enforced before a process is spawned");
    assert!(
        matches!(refused, PtyError::TooManySessions { max: MAX_SESSIONS }),
        "{refused}"
    );
    // The cap is the registry's, not the PTY's: a serial create is refused before the port is
    // named, let alone opened.
    let refused_serial = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new("/dev/no-such-serial-port")),
            24,
            80,
        )
        .await
        .expect_err("the cap applies to every session kind");
    assert!(
        matches!(
            refused_serial,
            PtyError::TooManySessions { max: MAX_SESSIONS }
        ),
        "{refused_serial}"
    );
    assert_eq!(
        fixture.registry.list().len(),
        MAX_SESSIONS,
        "the refused create added nothing"
    );

    for id in created {
        fixture
            .registry
            .close(&id)
            .await
            .expect("the session closes");
    }
}

#[tokio::test]
async fn the_sweeper_closes_a_session_idle_for_the_timeout() {
    let fixture = Fixture::new("pty-sweeper");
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

    fixture.advance(IDLE_TIMEOUT_MS - 1);
    fixture.registry.sweep_idle().await;
    assert_eq!(
        fixture.registry.list().len(),
        1,
        "one millisecond short of the timeout is not idle"
    );

    fixture.advance(1);
    fixture.registry.sweep_idle().await;
    assert!(
        fixture.registry.list().is_empty(),
        "the idle session is closed"
    );
    assert!(matches!(
        fixture.registry.read(&id, 0),
        Err(PtyError::UnknownSession { .. })
    ));
    assert!(
        fixture
            .saved_sessions()
            .iter()
            .all(|row| row.id != id.as_str()),
        "the swept session's state row is gone: {:?}",
        fixture.saved_sessions()
    );
}

#[tokio::test]
async fn the_state_document_lists_a_live_session_and_forgets_it_on_close() {
    let fixture = Fixture::new("pty-state");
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

    let rows = fixture.saved_sessions();
    let row = rows
        .iter()
        .find(|row| row.id == id.as_str())
        .unwrap_or_else(|| panic!("the live session is in the state document: {rows:?}"));
    assert_eq!(row.kind, SessionKind::Pty);
    assert_eq!(row.state, SessionState::Attached);

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");
    assert!(
        fixture
            .saved_sessions()
            .iter()
            .all(|row| row.id != id.as_str()),
        "a closed session is not in the state document"
    );
}

#[tokio::test]
async fn a_closed_id_is_never_reused() {
    let fixture = Fixture::new("pty-id-reuse");
    let first = fixture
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
        .expect("the first shell starts");
    fixture
        .registry
        .close(&first)
        .await
        .expect("the first session closes");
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
        .expect("the second shell starts");

    assert_ne!(second, first, "an id names one session for all time");
    assert!(matches!(
        fixture.registry.read(&first, 0),
        Err(PtyError::UnknownSession { .. })
    ));
}

#[tokio::test]
async fn reconcile_removes_rows_left_by_a_dead_process() {
    let fixture = Fixture::new("pty-reconcile");
    let mut state = fixture.store.load().expect("the fixture state loads");
    state.sessions.push(SessionRow {
        id: "session-999".to_owned(),
        kind: SessionKind::Pty,
        state: SessionState::Attached,
    });
    state.sessions.push(SessionRow {
        id: "ssh-1".to_owned(),
        kind: SessionKind::Ssh,
        state: SessionState::Attached,
    });
    state.sessions.push(SessionRow {
        id: "serial-1".to_owned(),
        kind: SessionKind::Serial,
        state: SessionState::Attached,
    });
    fixture.store.save(&state).expect("the stale state saves");

    fixture.registry.reconcile_state().await;

    let rows = fixture.saved_sessions();
    assert!(
        rows.iter().all(|row| row.id != "session-999"),
        "a pty row no live registry owns is a dead run's: {rows:?}"
    );
    assert!(
        rows.iter().all(|row| row.id != "ssh-1"),
        "an ssh row is this registry's to reconcile too: {rows:?}"
    );
    assert!(
        rows.iter().all(|row| row.id != "serial-1"),
        "a serial row is this registry's to reconcile too now that it owns serial sessions: {rows:?}"
    );
}

#[tokio::test]
async fn dropping_the_registry_kills_the_child() {
    let fixture = Fixture::new("pty-drop");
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
        .write(&id, b"echo PID=$$\n")
        .await
        .expect("the command is written");
    // The echoed command contains `PID=$$` too; the number parser skips it and finds the
    // output's `PID=<digits>` wherever an interactive shell put its prompt.
    let pid = read_number(&fixture.registry, &id, "PID=").await;

    drop(fixture);

    assert!(
        wait_until_dead(pid, Duration::from_secs(10)).await,
        "the registry drop left process {pid} running"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn closing_a_session_kills_a_background_job_in_its_own_process_group() {
    let fixture = Fixture::new("pty-descendants");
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
    let shell = fixture.registry.list()[0].pid.expect("the child has a pid");
    fixture
        .registry
        .write(&id, b"sleep 30 & echo BG=$!\n")
        .await
        .expect("the background job starts");
    // The echoed command contains `BG=$!` too; the number parser skips it and finds the
    // output's `BG=<digits>` wherever an interactive shell put its prompt.
    let background = read_number(&fixture.registry, &id, "BG=").await as i32;

    assert!(
        kill(Pid::from_raw(background), None::<Signal>).is_ok(),
        "the background job is running before the close"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");

    assert!(
        wait_until_dead(background as u32, Duration::from_secs(3)).await,
        "the background job {background} survived close of session {} (shell {shell})",
        id.as_str()
    );
    assert!(
        wait_until_dead(shell, Duration::from_secs(3)).await,
        "the direct child {shell} survived close of session {}",
        id.as_str()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn closing_after_a_natural_shell_exit_closes_its_background_jobs() {
    let fixture = Fixture::new("pty-natural-exit");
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
    let shell = fixture.registry.list()[0].pid.expect("the child has a pid");
    fixture
        .registry
        .write(&id, b"sleep 30 & echo BG=$!\n")
        .await
        .expect("the background job starts");
    let background = read_number(&fixture.registry, &id, "BG=").await as i32;
    assert!(
        kill(Pid::from_raw(background), None::<Signal>).is_ok(),
        "the background job is running before the shell exits"
    );

    fixture
        .registry
        .write(&id, b"exit\n")
        .await
        .expect("the exit command is written");

    // The background job still holds the PTY slave, so the reader does not see EOF; the shell is
    // a zombie until close. That is the state `try_wait` must reap, and the pid is still ours at
    // that point, so close can kill the session's other members.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut zombie = false;
    while Instant::now() < deadline {
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{shell}/stat")) {
            let state = stat
                .rsplit_once(')')
                .and_then(|(_, fields)| fields.split_whitespace().next());
            if state == Some("Z") {
                zombie = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(zombie, "the shell exited and waits to be reaped");
    assert!(
        process_is_dead(shell),
        "a zombie answers kill(0) but is not running"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the session closes");

    assert!(
        wait_until_dead(background as u32, Duration::from_secs(3)).await,
        "the background job {background} survived close after the shell exited"
    );
}

/// F4: the idle sweeper and the plain `close`/`close_with_txn` paths update the task's session
/// record and publish `task.session` closed (with the lifecycle source), never leaving a task
/// session stuck `open` after the terminal registry closed it.
#[tokio::test]
async fn sweep_and_plain_close_mark_task_sessions_closed_and_publish_event() {
    let fixture = Fixture::with_limits(
        "task-session-close",
        Limits {
            idle_timeout_ms: 1,
            ..Limits::default()
        },
    );
    let fixture = {
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
        fixture
    };
    let bus =
        Arc::new(summrise_bus::Bus::open(fixture._dir.join("journal")).expect("the journal opens"));
    fixture.registry.attach_bus(Arc::clone(&bus));
    let h = holder();
    let begun = fixture
        .txns
        .begin_task(
            &h,
            "Close sweep",
            None,
            None,
            summrise_core::task::TaskOrigin::Api,
            None,
            None,
            1_000,
        )
        .expect("the task begins");
    let swept = fixture
        .registry
        .create_in_task(
            h.clone(),
            Some(&begun.task.id),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the swept session opens");
    fixture
        .txns
        .attach_session(
            &begun.task.id,
            &summrise_core::SessionRef::new(swept.as_str()),
            "terminal",
            "terminal.create",
            &h,
            1_000,
        )
        .expect("the swept session attaches");
    fixture.advance(10);
    fixture.registry.sweep_idle().await;
    let after_sweep = fixture.txns.task(&begun.task.id).expect("the task exists");
    assert_eq!(
        after_sweep.sessions[swept.as_str()].state,
        "closed",
        "the sweeper closed the task's session record"
    );

    // A second session closed through the plain registry wrapper (panel/legacy close path).
    let closed = fixture
        .registry
        .create_in_task(
            h.clone(),
            Some(&begun.task.id),
            None,
            CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("the second session opens");
    fixture
        .txns
        .attach_session(
            &begun.task.id,
            &summrise_core::SessionRef::new(closed.as_str()),
            "terminal",
            "terminal.create",
            &h,
            1_010,
        )
        .expect("the second session attaches");
    fixture
        .registry
        .close(&closed)
        .await
        .expect("the second session closes");
    let after_close = fixture.txns.task(&begun.task.id).expect("the task exists");
    assert_eq!(
        after_close.sessions[closed.as_str()].state,
        "closed",
        "the plain close updated the task's session record"
    );

    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let mut events = Vec::new();
    while let Some(event) = subscription.try_next() {
        events.push(event);
    }
    let sweep_event = events
        .iter()
        .find(|event| {
            event.kind == "task.session"
                && event.payload["session_id"] == swept.as_str()
                && event.payload["state"] == "closed"
        })
        .expect("the sweeper published task.session closed");
    assert_eq!(sweep_event.payload["tool"], "terminal.sweep");
    assert!(sweep_event.payload.get("txn").is_none());
    let close_event = events
        .iter()
        .find(|event| {
            event.kind == "task.session"
                && event.payload["session_id"] == closed.as_str()
                && event.payload["state"] == "closed"
        })
        .expect("the plain close published task.session closed");
    assert_eq!(close_event.payload["tool"], "terminal.close");
    assert!(close_event.payload.get("txn").is_none());
}
