//! The terminal capability tests, moved out of `terminal.rs` as a pure move.

// These tests reach `exit_facts` through a real pty, which is Unix-only work. The parser's
// cross-platform cases live in `end_facts` below, so the exit-code/signal split is exercised on
// every target; `windows_tests` below executes the ConPTY path on Windows CI.
use std::fs;
use std::os::unix::io::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use summrise_core::{SessionKind, SessionState, GOAL_MAX_CHARS};

use crate::config::Release;
use crate::test_support::{process_is_dead, wait_until_dead, TempDir};

use super::*;

/// How long a test waits for a shell to produce its marker.
const MARKER_TIMEOUT: Duration = Duration::from_secs(10);

struct Fixture {
    /// Kept alive so the store's paths exist for the whole test; declared before the registry so
    /// it drops after it (the registry kills children, which writes nothing).
    _dir: TempDir,
    store: Store,
    now: Arc<AtomicU64>,
    registry: Arc<PtyRegistry>,
    state_lock: Arc<tokio::sync::Mutex<()>>,
    txns: Arc<crate::txns::TxnRegistry>,
    audit: Arc<crate::mcp::Audit>,
}

impl Fixture {
    fn new(label: &str) -> Fixture {
        Fixture::with_limits(label, Limits::default())
    }

    fn with_limits(label: &str, limits: Limits) -> Fixture {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let store = Store::new(dir.join("install"), &data, Release::standalone());
        // A device always has a document before it serves; the tests that do not care still want
        // a file to load, not the "absent document" convenience.
        store
            .save(&store.initial())
            .expect("the fixture state saves");

        let now = Arc::new(AtomicU64::new(1_000));
        let clock_now = Arc::clone(&now);
        let clock: Clock = Arc::new(move || clock_now.load(Ordering::SeqCst));
        let state_lock = Arc::new(tokio::sync::Mutex::new(()));
        let registry = Arc::new(PtyRegistry::with_clock(
            store.clone(),
            Arc::clone(&state_lock),
            clock,
            limits,
        ));
        let txns = Arc::new(crate::txns::TxnRegistry::new("terminal-test"));
        let audit = Arc::new(crate::mcp::Audit::new(&data));

        Fixture {
            _dir: dir,
            store,
            now,
            registry,
            state_lock,
            txns,
            audit,
        }
    }

    fn with_txn_cleanup(label: &str) -> Fixture {
        let fixture = Fixture::new(label);
        fixture
            .registry
            .attach_txn_cleanup(Arc::clone(&fixture.txns), Arc::clone(&fixture.audit));
        fixture
    }

    fn begin_session_txn(&self, id: &SessionId) -> summrise_core::Txn {
        self.txns
            .begin(
                holder(),
                "terminal session work",
                Some(summrise_core::SessionRef::new(id.as_str())),
                None,
                self.now.load(Ordering::SeqCst) as i64,
            )
            .expect("the session transaction begins")
    }

    fn audit_rows(&self) -> Vec<Value> {
        fs::read_to_string(self._dir.join("data").join("events.jsonl"))
            .expect("the cleanup audit is on disk")
            .lines()
            .map(|line| serde_json::from_str(line).expect("each audit row is JSON"))
            .collect()
    }

    fn close_at_barrier(
        registry: Arc<PtyRegistry>,
        id: SessionId,
        barrier: Arc<tokio::sync::Barrier>,
    ) -> tokio::task::JoinHandle<Result<Option<TxnId>, PtyError>> {
        tokio::spawn(async move {
            barrier.wait().await;
            registry.close_with_txn(&id).await
        })
    }

    fn advance(&self, milliseconds: u64) {
        self.now.fetch_add(milliseconds, Ordering::SeqCst);
    }

    fn saved_sessions(&self) -> Vec<SessionRow> {
        self.store
            .load()
            .expect("the state document loads")
            .sessions
    }
}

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
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    let audit = Arc::new(crate::mcp::Audit::new(&config.data));
    let plugins = Arc::new(crate::plugins::host::PluginHost::load(&config.data));
    let (_service, terminal, _browser, txns, _runs) = crate::mcp::service_with_terminal(
        &config,
        Limits::default(),
        audit,
        None,
        None,
        crate::restart::none(),
        plugins,
        None,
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

/// The default test door: the device's own, as the direct /mcp client arrives.
fn holder() -> Holder {
    Holder::install()
}

/// One holder, written the way a door writes it.
fn a_holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
    Holder {
        kind,
        token_id: token_id.map(str::to_owned),
    }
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

/// A pseudo-terminal pair standing in for a serial line.
///
/// A pty is not a UART: it has no line speed, and on Linux the termios ioctl that would apply
/// one is accepted as a no-op. That is why these tests need no hardware. `serialport` opens and
/// configures a port in one call, so on a platform whose pty refuses the ioctl the create is a
/// typed [`PtyError::Serial`] naming the path and the OS report — the tests below match that
/// case explicitly rather than skipping, because a test that silently proves nothing is worse
/// than one that says why it cannot run.
#[cfg(target_os = "linux")]
struct PtyLine {
    master: RawFd,
    slave: RawFd,
    path: PathBuf,
}

#[cfg(target_os = "linux")]
impl PtyLine {
    fn new() -> PtyLine {
        let pair = nix::pty::openpty(None, None).expect("a pty pair is created");
        let path = nix::unistd::ttyname(pair.slave).expect("the pty slave has a path");
        PtyLine {
            master: pair.master,
            slave: pair.slave,
            path,
        }
    }

    /// The path `terminal.create` names as the serial port.
    fn port(&self) -> &str {
        self.path.to_str().expect("the pty path is UTF-8")
    }

    /// Write from the far end of the line, as the device under test would answer.
    fn write(&self, bytes: &[u8]) {
        nix::unistd::write(self.master, bytes).expect("the far end writes the line");
    }

    /// Read the far end until `marker` arrives or the test's deadline expires.
    fn read_until_marker(&self, marker: &str) -> String {
        let deadline = Instant::now() + MARKER_TIMEOUT;
        let mut text = String::new();
        while Instant::now() < deadline && !text.contains(marker) {
            let mut fds = [nix::poll::PollFd::new(
                self.master,
                nix::poll::PollFlags::POLLIN,
            )];
            match nix::poll::poll(&mut fds, 100) {
                Ok(0) => continue,
                Ok(_) => {}
                Err(error) => panic!("polling the pty master: {error}"),
            }
            let mut buffer = [0u8; 256];
            let read =
                nix::unistd::read(self.master, &mut buffer).expect("the far end reads the line");
            text.push_str(&String::from_utf8_lossy(&buffer[..read]));
        }
        assert!(
            text.contains(marker),
            "the line carried {marker:?} to its far end within {MARKER_TIMEOUT:?}: {text:?}"
        );
        text
    }
}

#[cfg(target_os = "linux")]
impl Drop for PtyLine {
    fn drop(&mut self) {
        let _ = nix::unistd::close(self.master);
        let _ = nix::unistd::close(self.slave);
    }
}

/// Read until `marker` appears or the deadline expires, returning everything accumulated.
async fn read_until(registry: &PtyRegistry, id: &SessionId, marker: &str) -> String {
    let deadline = Instant::now() + MARKER_TIMEOUT;
    let mut cursor = 0;
    let mut text = String::new();
    while Instant::now() < deadline {
        let answer = registry.read(id, cursor).expect("a live session reads");
        if answer.cursor > cursor {
            text.push_str(&String::from_utf8_lossy(&answer.data));
            cursor = answer.cursor;
        }
        if text.contains(marker) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
}

/// Read a moving cursor until `marker` appears, stepping over the refusal a dropped cursor gets.
///
/// A stream larger than the ring cannot be read from cursor 0: the earliest cursor moves while
/// the client reads, so the client follows it exactly as a browser does.
async fn read_until_after_drop(registry: &PtyRegistry, id: &SessionId, marker: &str) {
    let deadline = Instant::now() + MARKER_TIMEOUT;
    let mut cursor = 0u64;
    let mut text = String::new();
    while Instant::now() < deadline {
        match registry.read(id, cursor) {
            Ok(answer) => {
                text.push_str(&String::from_utf8_lossy(&answer.data));
                cursor = answer.cursor;
            }
            Err(PtyError::CursorTooOld { earliest, .. }) => cursor = earliest,
            Err(error) => panic!("a live session reads: {error}"),
        }
        if text.contains(marker) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}");
}

/// A command written with a bare LF runs on a Unix pty, and so does one written with a CRLF.
///
/// The Unix pty has a line discipline, so both endings end a line and the shell runs what was
/// written. The Windows console needs a CR to run a line, so the PTY writer normalizes there;
/// this test is the guard that the normalization does not reach a Unix pty, and that the two
/// endings a client may write both work.
///
/// The markers are the shell's OUTPUT, not the text that was typed: `echo SUMMRISE$((6*7))`
/// prints `SUMMRISE42` and never prints the text it was given, so the marker proves the shell
/// ran the line rather than the pty echoing it.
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

/// Read until `marker` is followed by ASCII digits anywhere in the output.
///
/// The echoed command contains the marker too (with `$$`/`$!` after it), and an interactive
/// shell may print a prompt between the echo and the command's output. Neither position is a
/// contract, so this scans for the first `marker<digits>` anywhere instead of anchoring on a
/// line shape.
async fn read_number(registry: &PtyRegistry, id: &SessionId, marker: &str) -> u32 {
    let deadline = Instant::now() + MARKER_TIMEOUT;
    let mut cursor = 0;
    let mut text = String::new();
    while Instant::now() < deadline {
        let answer = registry.read(id, cursor).expect("a live session reads");
        if answer.cursor > cursor {
            text.push_str(&String::from_utf8_lossy(&answer.data));
            cursor = answer.cursor;
        }
        if let Some(number) = number_after(&text, marker) {
            return number;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{marker}<number> did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
}

/// The first number written immediately after `marker` anywhere in `text`.
fn number_after(text: &str, marker: &str) -> Option<u32> {
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        let after = &rest[index + marker.len()..];
        let digits: String = after
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        rest = after;
    }
    None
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

/// **A READ WAITING FOR THE FEED MUST NOT HOLD THE REGISTRY.**
///
/// A flooding line's reader holds its session's output lock on every chunk it appends. A read
/// that takes the registry lock and then waits for that ring turns one busy line into every
/// other terminal call timing out. This test fills a large retained tail, holds the ring as the
/// feed does, parks a read on it, and proves the read is parked *and* the registry is free —
/// the two facts that let another call (a `list`, a `create`, a `write`) run meanwhile.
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

/// A page is the oldest retained bytes, and its cursor advances by exactly what it carried;
/// paging the whole ring reconstructs the no-limit answer byte for byte.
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

/// A page does not soften a refusal: a cursor the ring dropped is still refused with the same
/// sentence, and the retained start it names is readable in pages.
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

/// A shell that exits naturally is reported once, with the child's own exit facts.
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

/// A shell killed by a signal is reported as a signal, not with an invented exit code.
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

#[test]
fn a_kind_this_build_cannot_create_is_a_typed_refusal() {
    let fixture = Fixture::new("pty-unsupported-kind");
    let error = Kind::parse("telnet").expect_err("telnet is not a session kind");

    match &error {
        PtyError::UnsupportedKind { kind, supported } => {
            assert_eq!(kind, "telnet", "the refusal names the kind it was given");
            assert!(
                supported.contains("pty")
                    && supported.contains("ssh")
                    && supported.contains("serial"),
                "the refusal names every supported kind: {supported}"
            );
        }
        other => panic!("an unsupported kind is a typed refusal, not {other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("not supported"), "{text}");
    assert!(
        text.contains("pty") && text.contains("ssh") && text.contains("serial"),
        "the refusal names what is supported: {text}"
    );
    assert!(
        fixture.registry.list().is_empty(),
        "a refused create publishes no session"
    );
    assert_eq!(Kind::parse("ssh").expect("ssh is supported"), Kind::Ssh);
    assert_eq!(
        Kind::parse("serial").expect("serial is supported"),
        Kind::Serial
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_serial_session_round_trips_through_a_pseudo_terminal() {
    let fixture = Fixture::new("serial-round-trip");
    let line = PtyLine::new();
    let port = line.port().to_owned();

    let opened = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new(&port)),
            24,
            80,
        )
        .await;
    let id = match opened {
        Ok(id) => id,
        Err(PtyError::Serial {
            port: refused,
            message,
        }) => panic!(
            "serialport refused to configure the pty at {refused}: {message} \
             (a pty is not a UART; this test needs a platform whose pty accepts the termios ioctl)"
        ),
        Err(other) => panic!("a serial session opens on the pty slave: {other}"),
    };

    let info = &fixture.registry.list()[0];
    assert_eq!(info.kind, Kind::Serial, "the list names the serial kind");
    assert_eq!(info.shell, port, "the list names the port it opened");
    assert_eq!(info.pid, None, "a serial session is not a child process");
    assert!(info.alive, "a freshly opened serial line is alive");

    let row = fixture
        .saved_sessions()
        .into_iter()
        .find(|row| row.id == id.as_str())
        .expect("the live serial session is in the state document");
    assert_eq!(row.kind, SessionKind::Serial);
    assert_eq!(row.state, SessionState::Attached);

    // Device -> line: write on the session, read at the far end of the pty.
    fixture
        .registry
        .write(&id, b"SUMMRISE-DOWN\n")
        .await
        .expect("the bytes go to the line");
    line.read_until_marker("SUMMRISE-DOWN");

    // Line -> device: write at the far end, read through the session's ring.
    line.write(b"SUMMRISE-UP\n");
    let text = read_until(&fixture.registry, &id, "SUMMRISE-UP").await;
    assert!(
        text.contains("SUMMRISE-UP"),
        "the line's answer is the session's output: {text:?}"
    );

    // A serial line has no window: resizing it succeeds as a no-op, so a client that resizes
    // every session uniformly does not have to special-case serial.
    fixture
        .registry
        .resize(&id, 40, 120)
        .await
        .expect("a serial resize is a successful no-op");
    assert_eq!(
        fixture.registry.list()[0].kind,
        Kind::Serial,
        "the no-op did not turn the session into another kind"
    );

    fixture
        .registry
        .close(&id)
        .await
        .expect("the serial session closes");
    assert!(
        fixture.registry.list().is_empty(),
        "a closed serial session is not listed"
    );
    assert!(
        matches!(
            fixture.registry.read(&id, 0),
            Err(PtyError::UnknownSession { .. })
        ),
        "a closed serial session cannot be read"
    );
    assert!(
        matches!(
            fixture.registry.write(&id, b"x").await,
            Err(PtyError::UnknownSession { .. })
        ),
        "a closed serial session cannot be written"
    );
    assert!(
        fixture.saved_sessions().is_empty(),
        "a closed serial session's state row is gone"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_missing_serial_port_is_a_typed_refusal_naming_it() {
    let fixture = Fixture::new("serial-missing-port");
    let missing = fixture._dir.join("no-such-serial-port");
    assert!(!missing.exists(), "the fixture path is genuinely absent");
    let port = missing.to_str().expect("the fixture path is UTF-8");

    let error = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new(port)),
            24,
            80,
        )
        .await
        .expect_err("there is no device at that path");

    match &error {
        PtyError::Serial {
            port: refused,
            message,
        } => {
            assert_eq!(refused, port, "the refusal names the port it tried");
            assert!(
                !message.is_empty(),
                "the refusal keeps the OS report instead of replacing it"
            );
            let message = message.to_lowercase();
            assert!(
                message.contains("no such file") || message.contains("not found"),
                "the OS says the path does not exist: {message}"
            );
        }
        other => panic!("a missing port is the typed serial refusal, not {other:?}"),
    }
    let text = error.to_string();
    assert!(
        text.contains(port),
        "the rendered refusal names the port: {text}"
    );
    assert!(
        fixture.registry.list().is_empty(),
        "a refused create publishes no session"
    );
    assert!(
        fixture.saved_sessions().is_empty(),
        "a refused create publishes no state row"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_second_create_on_a_held_serial_port_is_refused_and_close_releases_it() {
    let fixture = Fixture::new("serial-port-busy");
    let line = PtyLine::new();
    let port = line.port();
    let first = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new(port)),
            24,
            80,
        )
        .await
        .expect("the first session opens the port");

    let refused = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new(port)),
            24,
            80,
        )
        .await
        .expect_err("the port already has a session");
    match &refused {
        PtyError::PortBusy {
            port: refused_port,
            holder,
        } => {
            assert_eq!(refused_port, port, "the refusal names the port it tried");
            assert_eq!(
                holder,
                first.as_str(),
                "the refusal names the session that holds it"
            );
        }
        other => panic!("a held port is the typed busy refusal, not {other:?}"),
    }
    let text = refused.to_string();
    assert!(
        text.contains(port) && text.contains(first.as_str()),
        "the rendered refusal names the port and its holder: {text}"
    );
    assert_eq!(
        fixture.registry.list().len(),
        1,
        "the refused create did not publish a second session"
    );
    assert_eq!(
        fixture.registry.list()[0].id,
        first,
        "the first session still holds the port"
    );
    assert!(
        fixture
            .saved_sessions()
            .iter()
            .filter(|row| row.kind == SessionKind::Serial)
            .count()
            == 1,
        "the refused create wrote no second state row: {:?}",
        fixture.saved_sessions()
    );

    // The claim follows the session: close releases it and the same port opens again.
    fixture
        .registry
        .close(&first)
        .await
        .expect("the holder closes");
    let second = fixture
        .registry
        .create(
            holder(),
            None,
            CreateTarget::Serial(SerialTarget::new(port)),
            24,
            80,
        )
        .await
        .expect("the closed port is free again");
    assert_ne!(second, first, "the second session has its own id");
    fixture
        .registry
        .close(&second)
        .await
        .expect("the second session closes");
}

#[test]
fn serial_framing_the_build_does_not_support_is_refused_not_defaulted() {
    // A typo in a wire format must not open a port with the default and corrupt every frame.
    let target = SerialTarget {
        data_bits: 9,
        ..SerialTarget::new("/dev/null")
    };
    match validate_serial(&target) {
        Err(PtyError::SerialConfig {
            field,
            value,
            accepted,
        }) => {
            assert_eq!(field, "data_bits");
            assert_eq!(value, "9");
            assert!(accepted.contains('8'), "{accepted}");
        }
        other => panic!("data_bits 9 is a typed refusal, not {other:?}"),
    }

    let target = SerialTarget {
        stop_bits: 3,
        ..SerialTarget::new("/dev/null")
    };
    assert!(
        matches!(
            validate_serial(&target),
            Err(PtyError::SerialConfig {
                field: "stop_bits",
                ..
            })
        ),
        "stop bits 3 is refused"
    );

    let target = SerialTarget {
        baud: 0,
        ..SerialTarget::new("/dev/null")
    };
    assert!(
        matches!(
            validate_serial(&target),
            Err(PtyError::SerialConfig { field: "baud", .. })
        ),
        "a zero baud rate is refused"
    );

    match Parity::parse("MARK") {
        Err(PtyError::SerialConfig {
            field,
            value,
            accepted,
        }) => {
            assert_eq!(field, "parity");
            assert_eq!(value, "MARK", "the refusal keeps the value it was given");
            assert!(
                accepted.contains("odd") && accepted.contains("none"),
                "{accepted}"
            );
        }
        other => panic!("parity MARK is a typed refusal, not {other:?}"),
    }
    // The old agent's spelling is case-insensitive; the wire's lowercase form is accepted too.
    assert_eq!(
        Parity::parse("EVEN").expect("parity is case-insensitive"),
        Parity::Even
    );
    assert_eq!(
        Parity::parse("none").expect("no parity is the default"),
        Parity::None
    );

    validate_serial(&SerialTarget::new("/dev/null")).expect("115200 8N1 is accepted");
}

/// A lock that is still dying is waited out, not reported as a busy port.
///
/// `flock` belongs to the open file description and `fork` copies the descriptor table, so a
/// child forked while a session held the port keeps that description — and its lock — until it
/// execs, because `O_CLOEXEC` acts at exec and not at fork. Another capability's child (a PTY
/// shell, a `runs.exec`) forked in that window keeps a just-closed port locked for
/// milliseconds, and the operator must not be told the port is busy.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_lock_that_is_still_dying_is_waited_out() {
    let fixture = Fixture::new("serial-dying-lock");
    let line = PtyLine::new();
    // The dying holder: an exclusive lock on the port that a concurrent close has not released
    // yet.
    let holder = open_serial(
        line.port(),
        115_200,
        DataBits::Eight,
        SerialParity::None,
        StopBits::One,
    )
    .expect("the holder takes the lock");
    let released = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(holder);
    });

    let session = fixture
        .registry
        .create(
            Holder::install(),
            None,
            CreateTarget::Serial(SerialTarget::new(line.port())),
            24,
            80,
        )
        .await
        .expect("the create waits out the lock instead of refusing a free port");
    released.await.expect("the holder drops");
    fixture
        .registry
        .close(&session)
        .await
        .expect("the session closes");
}

/// A port another program really holds is still refused, after a bounded wait.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_held_for_longer_than_the_patience_is_still_refused() {
    let fixture = Fixture::new("serial-held-long");
    let line = PtyLine::new();
    let _holder = open_serial(
        line.port(),
        115_200,
        DataBits::Eight,
        SerialParity::None,
        StopBits::One,
    )
    .expect("the holder takes the lock");

    let started = Instant::now();
    let error = fixture
        .registry
        .create(
            Holder::install(),
            None,
            CreateTarget::Serial(SerialTarget::new(line.port())),
            24,
            80,
        )
        .await
        .expect_err("a port another holder keeps is still refused");
    let waited = started.elapsed();
    assert!(
        matches!(error, PtyError::Serial { .. }),
        "the refusal is the serial open's own: {error}"
    );
    assert!(
        waited >= SERIAL_LOCK_PATIENCE,
        "the wait is the bounded patience, not an instant refusal: {waited:?}"
    );
    assert!(
        waited < SERIAL_LOCK_PATIENCE * 4,
        "and it does not outlast the bound: {waited:?}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_sweeper_closes_an_idle_serial_session() {
    let fixture = Fixture::new("serial-sweeper");
    let line = PtyLine::new();
    let id = fixture
        .registry
        .create(
            Holder::install(),
            None,
            CreateTarget::Serial(SerialTarget::new(line.port())),
            24,
            80,
        )
        .await
        .expect("a serial session opens");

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
        "the idle serial session is closed by the same sweeper"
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
        "the swept serial session's state row is gone: {:?}",
        fixture.saved_sessions()
    );

    // The sweep released the port's claim too, not just its session row.
    let again = fixture
        .registry
        .create(
            Holder::install(),
            None,
            CreateTarget::Serial(SerialTarget::new(line.port())),
            24,
            80,
        )
        .await
        .expect("the swept port is free again");
    fixture
        .registry
        .close(&again)
        .await
        .expect("the reopened session closes");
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

#[test]
fn an_empty_shell_names_the_platform_default() {
    // A pure test: the default program is the platform's, and spawning it would only add an
    // environment assumption (a runner without `bash`) to a rule about argument resolution.
    assert_eq!(resolve_shell(None), default_shell());
    assert_eq!(resolve_shell(Some("")), default_shell());
    assert_eq!(resolve_shell(Some("/bin/sh")), "/bin/sh");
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

// Linux: the test proves the shell is stopped through `/proc/<pid>/stat`. The capability's
// bound itself is portable; the observation is not.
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

// Linux: the session scan that reaches a background job in its own process group is the Linux
// `/proc` implementation. On other Unix only the process group can be signalled, which is the
// documented limitation of the fallback, so this test would fail there by design.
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

// Linux: the zombie is observed through `/proc/<pid>/stat`. The close path itself is Unix; the
// observation is Linux.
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

#[test]
fn the_ring_keeps_the_newest_cap_bytes_and_refuses_lost_cursors() {
    let mut ring = Ring::new(8);
    ring.append(b"0123456789");

    assert_eq!(ring.total(), 10);
    assert_eq!(ring.earliest(), 2);
    assert!(
        matches!(
            ring.read_from(0, None),
            Err(PtyError::CursorTooOld {
                cursor: 0,
                earliest: 2
            })
        ),
        "bytes the ring dropped are not invented"
    );
    assert!(matches!(
        ring.read_from(11, None),
        Err(PtyError::CursorAhead {
            cursor: 11,
            total: 10
        })
    ));

    assert_eq!(
        ring.read_from(2, None).expect("the retained tail reads"),
        (b"23456789".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(9, None)
            .expect("a mid-tail cursor reads only what follows"),
        (b"9".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(10, None)
            .expect("a caught-up cursor reads nothing"),
        (Vec::new(), 10)
    );

    // A page is the oldest bytes from the cursor, and its cursor advances by exactly what it
    // carried — never to the ring's end.
    assert_eq!(
        ring.read_from(2, Some(3)).expect("a page reads"),
        (b"234".to_vec(), 5)
    );
    assert_eq!(
        ring.read_from(5, Some(100))
            .expect("a page larger than the tail reads the tail"),
        (b"56789".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(10, Some(1))
            .expect("a caught-up page is empty"),
        (Vec::new(), 10)
    );
    // The limit does not soften a refusal: a dropped cursor and a cursor past the end are the
    // same typed errors they are without one.
    assert!(matches!(
        ring.read_from(0, Some(1)),
        Err(PtyError::CursorTooOld { .. })
    ));
    assert!(matches!(
        ring.read_from(11, Some(1)),
        Err(PtyError::CursorAhead { .. })
    ));
}

#[test]
fn a_number_is_found_wherever_the_prompt_put_it() {
    // The shape a CI runner produced: the shell echoed the command, then printed its prompt, then
    // ran it. The echo must be skipped (`$$` is not a number) and the prompt must not be required
    // to be absent.
    assert_eq!(
        number_after("$ echo PID=$$\r\n$ PID=3769\r\n$ ", "PID="),
        Some(3769)
    );
    assert_eq!(number_after("$ echo BG=$!\r\nBG=42\r\n$ ", "BG="), Some(42));
    assert_eq!(number_after("PID=3769", "PID="), Some(3769));
    assert_eq!(number_after("no marker here", "PID="), None);
    assert_eq!(number_after("PID=$! still not a number", "PID="), None);
    // A marker followed by a prompt or a word is not a number; only `<marker><digits>` counts.
    assert_eq!(number_after("PID= value 7", "PID="), None);
}

#[test]
fn a_size_of_zero_or_beyond_the_cap_is_refused() {
    for (rows, cols) in [
        (0, 80),
        (24, 0),
        (MAX_DIMENSION + 1, 80),
        (24, MAX_DIMENSION + 1),
    ] {
        let error = validate_size(rows, cols).expect_err("that size is outside the cap");
        assert!(
            matches!(error, PtyError::InvalidSize { .. }),
            "{rows}x{cols}: {error:?}"
        );
    }
    validate_size(1, 1).expect("the smallest terminal is legal");
    validate_size(MAX_DIMENSION, MAX_DIMENSION).expect("the largest terminal is legal");
}

#[test]
fn the_shell_fallback_finds_the_first_candidate_that_exists() {
    let root = std::env::temp_dir().join(format!("summrise-shell-{}", std::process::id()));
    let first = root.join("first");
    let second = root.join("second");
    std::fs::create_dir_all(&first).expect("first");
    std::fs::create_dir_all(&second).expect("second");
    std::fs::write(second.join("powershell.exe"), b"stub").expect("stub");
    let directories = [first.clone(), second.clone()];

    assert_eq!(
        find_program("powershell.exe", &directories, &[".exe", ""]),
        Some(second.join("powershell.exe")),
        "a shell that exists in a later directory is found"
    );
    assert_eq!(
        find_program("pwsh.exe", &directories, &[".exe", ""]),
        None,
        "a shell that exists nowhere is not invented"
    );

    // A name that already carries its extension is not given a second one.
    assert_eq!(
        find_program("powershell.exe", &directories, &[".exe"]),
        Some(second.join("powershell.exe"))
    );

    // A path is checked as given, not searched for.
    assert_eq!(
        find_program(
            &second.join("powershell.exe").to_string_lossy(),
            &[],
            &[".exe"]
        ),
        Some(second.join("powershell.exe"))
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[test]
fn a_screen_drops_the_escapes_a_terminal_would_consume() {
    let raw = b"\x1b[31mred\x1b[0m plain\r\n\x1b]0;title\x07after";
    assert_eq!(screen_text(raw, 10), "red plain\nafter");
}

#[test]
fn a_screen_keeps_only_the_last_lines_a_person_would_see() {
    let raw = b"one\n\ntwo\nthree\n";
    assert_eq!(screen_text(raw, 2), "two\nthree");
    assert_eq!(screen_text(raw, 10), "one\n\ntwo\nthree");
    assert_eq!(screen_text(raw, 0), "");
}

#[test]
fn a_screen_strips_an_osc_terminated_by_st() {
    let raw = b"a\x1b]8;;https://example.test\x1b\\b";
    assert_eq!(screen_text(raw, 10), "ab");
}
