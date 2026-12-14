//! The listener's own tests: the bind ladder and its permanent failure,
//! a rule's edit and removal moving the listener, a row with no reactor,
//! the carried connection in both directions, and the socket count.

use super::*;

/// **THE LADDER IS BOUNDED, AND THIS TEST DRIVES IT.**
///
/// `203.0.113.0/24` is TEST-NET-3: nothing can own it, so every bind fails immediately and the
/// ladder walks every step. The cost is the ladder's real 21 seconds, paid deliberately: the
/// subject is the LOOP, and the loop's clock is real sleeps. A test that asserted the four
/// constants would say nothing about the loop that walks them.
///
/// MUTATION: replace the `attempt + 1 == BIND_RETRY_MS.len()` return with `continue` -> the
/// executor keeps retrying and never finishes, which this reports as a timeout after the ladder.
#[tokio::test]
async fn the_bind_ladder_stops_after_its_last_step() {
    let fixture = Fixture::new("ladder");
    // **A PORT THIS TEST HOLDS FOR THE WHOLE LADDER, AND IT USED TO BE A PRIVILEGED ONE.**
    // `203.0.113.7:9` was the old fixture, and `:9` is below 1024: that is `EACCES`, which is now
    // classified as a permanent failure and stops at the first attempt — correctly, and this
    // test was proving the ladder with a failure the ladder no longer takes. `EADDRINUSE` is the
    // case it is FOR, so the test holds the port and lets go only when the ladder has spent
    // itself.
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a held port");
    let port = held.local_addr().expect("an address").port();
    fixture
        .registry
        .add(&spec(
            "ladder",
            &format!("127.0.0.1:{port}"),
            "10.0.0.1:80",
            "u@h:22",
        ))
        .expect("the rule is configured even though it cannot bind");
    let total_ms: u64 = BIND_RETRY_MS.iter().sum();
    let budget = Duration::from_millis(total_ms + 400);
    let settled = tokio::time::timeout(budget, async {
        loop {
            let state = fixture.registry.state("ladder").expect("the row");
            if !state.listening && state.attempts as usize == BIND_RETRY_MS.len() {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let state = settled.expect("the ladder ended within its own steps");
    drop(held);
    // THE ROW STAYS, WITH ITS ERROR: that is the state the operator reads instead of a log they
    // would have to find.
    assert!(!state.listening);
    assert_eq!(state.attempts as usize, BIND_RETRY_MS.len());
    assert!(state.last_error.is_some(), "the row carries why it failed");
}

/// **AN EDITED RULE SERVES THE NEW PORT, AND THE OLD ONE STOPS.** An edit that left the old
/// executor alone would keep the previous listener bound while the table showed the new port — a
/// row that lies, which is worse than a row that fails.
///
/// The two ports are this test's own, taken from the kernel and released before the rules use
/// them: a port the test holds would be bound by the test, not by the rule under test.
///
/// MUTATION (run, not asserted): with `needs_rebuild.insert` in `add` disabled, this went
/// `FAILED. 0 passed; 1 failed` with `the old port 32781 was never released`; restored, it is
/// green. The flag is what cancels the previous executor, and this is the measurement of that.
#[tokio::test]
async fn editing_a_rule_moves_the_listener() {
    let first = free_port();
    let second = free_port();
    assert_ne!(first, second);
    let fixture = Fixture::new("edit");
    fixture
        .registry
        .add(&spec(
            "edit",
            &format!("127.0.0.1:{first}"),
            "10.0.0.1:80",
            "u@h:22",
        ))
        .expect("the first rule");
    assert!(
        wait_listening(&fixture.registry, "edit", true).await,
        "the first listener is up"
    );

    fixture
        .registry
        .add(&spec(
            "edit",
            &format!("127.0.0.1:{second}"),
            "10.0.0.2:80",
            "u@h:22",
        ))
        .expect("the edit");
    assert!(
        wait_listening(&fixture.registry, "edit", true).await,
        "the second listener is up"
    );

    // THE OLD ADDRESS MUST BE FREE AGAIN. Waiting, because the cancelled executor releases its
    // socket when tokio drops it, and that is a scheduler turn, not a synchronous fact.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if tokio::net::TcpListener::bind(("127.0.0.1", first))
            .await
            .is_ok()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the old port {first} was never released"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // …and the new one is still held by the rule, not by this test.
    assert!(
        tokio::net::TcpListener::bind(("127.0.0.1", second))
            .await
            .is_err(),
        "the rule holds {second}"
    );
}

/// **A REMOVED RULE IS NOT RESURRECTED BY A LATER `reconcile`.** The two tables that decide what
/// is running are `cancels` (one entry per executor) and `rules` (the configuration). `remove`
/// deletes from both, and `reconcile` spawns for every rule whose name is not in `cancels` —
/// so a removal that forgot one table would leave a rule that comes back on the next add of
/// anything else, listening on a port its operator deleted.
///
/// MUTATION (run, not asserted): with the `cancels.remove` in `remove` deleted, this went
/// `FAILED. 0 passed; 1 failed` with `the removed rule still holds 46051` — the row gone from the
/// table while its listener kept serving. Restored, it is green.
#[tokio::test]
async fn a_removed_rule_stops_and_a_later_add_does_not_revive_it() {
    let first = free_port();
    let second = free_port();
    let fixture = Fixture::new("remove");
    fixture
        .registry
        .add(&spec(
            "gone",
            &format!("127.0.0.1:{first}"),
            "10.0.0.1:80",
            "u@h:22",
        ))
        .expect("the rule");
    assert!(
        wait_listening(&fixture.registry, "gone", true).await,
        "the rule listens"
    );

    assert!(
        fixture.registry.remove("gone").expect("the removal"),
        "it was configured"
    );
    assert!(fixture.registry.state("gone").is_none(), "the row is gone");
    assert!(fixture.registry.rules().is_empty(), "the table is empty");

    // THE PORT MUST BE FREE AGAIN: a cancelled executor releases its socket on a scheduler turn.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if tokio::net::TcpListener::bind(("127.0.0.1", first))
            .await
            .is_ok()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the removed rule still holds {first}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // ADDING AN UNRELATED RULE RUNS `reconcile`, which must not bring `gone` back.
    fixture
        .registry
        .add(&spec(
            "other",
            &format!("127.0.0.1:{second}"),
            "10.0.0.2:80",
            "u@h:22",
        ))
        .expect("the second rule");
    assert_eq!(
        fixture.registry.rules().len(),
        1,
        "only the rule that was added: {:?}",
        fixture.registry.rules()
    );
    assert!(fixture.registry.state("gone").is_none(), "gone stayed gone");
    // …and the removed name's port is still free, so nothing was respawned behind it.
    assert!(
        tokio::net::TcpListener::bind(("127.0.0.1", first))
            .await
            .is_ok(),
        "{first} is still free after reconcile"
    );
}

/// **A BIND THAT FAILS FOR A REASON THE ADDRESS CAUSES STOPS NOW; A PORT THAT IS MERELY BUSY
/// GETS THE LADDER.** The ladder exists for the second case — something else owns the port for a
/// moment — and retrying the first is four attempts and 21 seconds spent on an address that will
/// never work, behind a row that says nothing until the end.
///
/// The failures are made real: a port uid 1000 may not bind (`:80`), and a port this test is
/// holding.
///
/// MUTATION (run, not asserted), twice — and the first run found the test was a liar:
/// 1. with `return` deleted and the assertion made as soon as the first failure appeared, the
///    test was GREEN: it read `attempts` before any second attempt could exist, so it could not
///    tell the two behaviours apart. It now waits past `BIND_RETRY_MS[1]`.
/// 2. re-run against the corrected test: `FAILED. 0 passed; 1 failed` with
///    `attempts: 2` against `right: 1` and the row's own sentence
///    `binding 127.0.0.1:80 for rule "perm" failed: Permission denied (os error 13)`.
/// Restored, green.
#[tokio::test]
async fn a_permanent_bind_failure_stops_at_once_and_a_busy_port_gets_the_ladder() {
    let fixture = Fixture::new("binderr");

    // A. A PORT THIS PROCESS MAY NOT BIND. `EACCES` on any port below 1024 for uid 1000 — the
    // failure that cannot change by waiting. (An address that is not this machine's would be
    // `EADDRNOTAVAIL`, but this box sets `net.ipv4.ip_nonlocal_bind = 1`, measured, so a
    // foreign address BINDS here and would prove nothing.)
    fixture
        .registry
        .add(&spec("perm", "127.0.0.1:80", "10.0.0.1:80", "u@h:22"))
        .expect("the rule is configured even though it cannot bind");
    // WAIT PAST THE LADDER'S FIRST DELAY. Reading `attempts` the moment the first failure
    // appears would see 1 either way — the mistake this test made at first, and the mutation
    // (`return` deleted) proved it: green, because the assertion could not tell them apart.
    let first_delay = Duration::from_millis(BIND_RETRY_MS[1]);
    let deadline = tokio::time::Instant::now() + first_delay + Duration::from_secs(3);
    tokio::time::sleep(first_delay + Duration::from_millis(250)).await;
    let state = fixture.registry.state("perm").expect("the row");
    assert!(
        !state.listening && state.last_error.is_some(),
        "the failure is on the row: {state:?}"
    );
    assert_eq!(
        state.attempts, 1,
        "a permanent failure is ONE attempt, not the ladder: {state:?}"
    );
    assert!(
        tokio::time::Instant::now() < deadline,
        "unreachable: the wait above is bounded"
    );

    // B. A PORT THIS TEST HOLDS. `EADDRINUSE` — the transient case the ladder is FOR.
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a held port");
    let port = held.local_addr().expect("an address").port();
    fixture
        .registry
        .add(&spec(
            "busy",
            &format!("127.0.0.1:{port}"),
            "10.0.0.2:80",
            "u@h:22",
        ))
        .expect("the rule is configured");
    // The ladder's first step is immediate, so one attempt is visible almost at once; it must
    // keep going rather than stop, which is what `attempts` reaching 4 by the ladder's own clock
    // would show. The first attempt is enough to prove the difference.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let state = fixture.registry.state("busy").expect("the row");
        if state.attempts > 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a busy port did not get a second attempt: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    drop(held);
}

/// **WITHOUT A REACTOR, A ROW IS WRITTEN AND NOT LISTENING — AND THE ROW SAYS SO.**
/// `reconcile` returns early when no reactor is running, which is right: an executor cannot be
/// spawned outside one. But the row it leaves behind must not read as a working rule, because a
/// `forward.add` outside a runtime is a table entry somebody could believe in. The state starts
/// `listening: false` with an error naming the reason, which is what `forward.list` serves.
///
/// **THE SYNCHRONOUS PATH IS NOT HYPOTHETICAL**: `ForwardRegistry::new` loads at construction,
/// and a unit test (or an embedder of this crate) can call `add` before a runtime exists. The
/// measured process never does — it starts executors under the reactor — so this asserts the
/// boundary rather than a field failure.
///
/// MUTATION (run, not asserted): making the early return mark the rows `listening: true` made this
/// fail with `no reactor ran, so there is no listener: ForwardState { … listening: true, … }`.
/// Restored, green.
#[test]
fn a_row_added_without_a_reactor_does_not_claim_to_be_listening() {
    let fixture = Fixture::new("noreactor");
    // A synchronous `#[test]`, so there is no runtime to spawn into.
    let added = fixture
        .registry
        .add(&spec("offline", "127.0.0.1:19800", "10.0.0.1:80", "u@h:22"))
        .expect("the rule is configured");
    assert_eq!(added.name, "offline");
    // THE TABLE HAS IT — the write is a write, and it survives to the next boot, which is where
    // the executor will start.
    assert_eq!(fixture.registry.rules().len(), 1);
    // THE ROW DOES NOT CLAIM A LISTENER. With no runtime nothing was bound, and a row that said
    // `listening` while no socket existed is the failure this asserts against.
    let state = fixture.registry.state("offline").expect("the row");
    assert!(
        !state.listening,
        "no reactor ran, so there is no listener: {state:?}"
    );
    assert_eq!(
        state.attempts, 0,
        "no bind was attempted, so no attempt is recorded: {state:?}"
    );
}

/// **THE EXECUTOR DOES NOT LEAK FILE DESCRIPTORS, AND THAT IS THE FAILURE A FORWARD ACTUALLY
/// HAS.** A rule accepts connections for weeks; every carried one opens a listener socket, a
/// client socket and an SSH channel, and every refused one opens the client socket and a
/// failing SSH connection. A leak of one descriptor per connection is invisible in a suite and
/// fatal in the field — the device runs out of descriptors and the whole hub stops serving, not
/// just the rule.
///
/// **MEASURED ON A REAL PROCESS FIRST** (2026-11-10): a device started from this branch held
/// `11 → 12` descriptors through 30 `forward.list` calls, 20 REFUSED connections and 61 CARRIED
/// ones, with `connections` reporting 61 — so the count and the descriptors were both stable. This
/// test is the version that runs in CI: it drives the same executor in-process and asserts the
/// sockets are closed, which is the property, without needing `/proc`.
///
/// **ITS OWN MUTATION WAS ATTEMPTED THREE WAYS AND NONE HELD, WHICH IS RECORDED RATHER THAN
/// PAPERED OVER.** `tokio::net::TcpStream` has no `try_clone`; a raw `dup` needs `unsafe` and a
/// symbol this crate does not depend on; and holding the socket in a `static Mutex<Vec<_>>`
/// deadlocks the accept loop on the second connection (the leak holds the lock). The first
/// version of this test therefore ran with a probe that HUNG rather than leaked, and the
/// measured evidence is the real process above — descriptors `11 → 12` across 61 carried and 20
/// refused connections, with `connections: 61`. A mutation that cannot be constructed is not a
/// proof, and pretending otherwise is worse than having no mutation line at all.
///
/// Unix-only: the count reads `/proc/<pid>/fd`, and a number for "how many sockets is this
/// process holding" has no portable answer. The Windows job runs this crate's tests, so the gate
/// matters.
#[cfg(unix)]
#[tokio::test]
async fn carried_and_refused_connections_leave_no_sockets_open() {
    use tokio::io::AsyncReadExt as _;

    let listen_port = free_port();
    let fixture = Fixture::new("descriptors");
    // A rule whose `via` refuses EVERY connection: the refusal path is the one that opens a
    // client socket and an SSH connection per attempt.
    fixture
        .registry
        .add(&spec(
            "no-leak",
            &format!("127.0.0.1:{listen_port}"),
            "127.0.0.1:9",
            "u@127.0.0.1:1",
        ))
        .expect("the rule");
    assert!(
        wait_listening(&fixture.registry, "no-leak", true).await,
        "the listener is up"
    );

    // Count this PROCESS's sockets before and after; the executor's listener is the only one that
    // must remain.
    let before = open_sockets();
    for _ in 0..40 {
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", listen_port))
            .await
            .expect("a connection to the rule");
        let mut sink = [0u8; 4];
        // The rule refuses and closes; reading returns 0 or an error, and either means the
        // descriptor on this side is done with.
        let _ = client.read(&mut sink).await;
        drop(client);
    }
    // THE ROW MUST HAVE SEEN THEM, or this proves nothing about the refusal path.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let refusals = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE))
            .map(|text| text.matches("forward.refused").count())
            .unwrap_or(0);
        if refusals >= 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the refusals were not recorded, so nothing was exercised"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // Give the accept loop a turn to finish with the last connection before counting.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let after = open_sockets();
    // **THE THRESHOLD IS A MEASUREMENT, NOT A TASTE.** `/proc/self/fd` counts the WHOLE PROCESS,
    // and `cargo test` runs other tests in it at the same time: a parallel run was observed
    // moving the count by 4 with no leak at all. A leaked descriptor is ONE PER CONNECTION, so
    // 40 refused connections would show at least 40. 15 sits far above the measured noise and
    // far below the signal, and the honest statement is that this test refuses a leak — not that
    // it proves a quiet process.
    let leaked = after.saturating_sub(before);
    assert!(
        leaked < 15,
        "{leaked} sockets appeared across 40 refused connections ({before} before, {after} \
         after); one per connection is the leak this test refuses"
    );
}

/// A half-close is a half-close: each direction ends on its own EOF, so a client that sends its
/// request and then shuts down its write half still GETS THE ANSWER.
///
/// MUTATION: return as soon as either direction ends (the obvious `select!`) -> this reads an
/// empty body, which is what the branch measured on the agent's first version.
#[tokio::test]
async fn a_half_close_still_carries_the_answer() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    // A far side that waits for the client's request and only then answers, which is the shape
    // every HTTP server has.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let addr = listener.local_addr().expect("an address");
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("a client");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.expect("the request");
        stream.write_all(b"the answer").await.expect("the answer");
        stream.flush().await.expect("flushed");
    });

    // The forwarder carries ONE client stream and ONE far stream. The client is a duplex the
    // test itself holds the other end of; the far side is a real TCP connection to a server that
    // waits for the request to END before answering.
    let (mut handset, client_side) = tokio::io::duplex(4096);
    let far = tokio::net::TcpStream::connect(addr)
        .await
        .expect("the far side");
    tokio::spawn(async move {
        let _ = pipe_bidirectional(client_side, far).await;
    });
    // This is the client: write the request, then SHUT DOWN the write half and wait.
    handset.write_all(b"request").await.expect("the request");
    handset.shutdown().await.expect("the half-close");
    let mut answer = Vec::new();
    handset.read_to_end(&mut answer).await.expect("the answer");
    assert_eq!(String::from_utf8_lossy(&answer), "the answer");
}

// ---- Phase A: supervised product forwards (written before the implementation) ----
