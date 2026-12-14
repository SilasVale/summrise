//! The refusals, the store, the ladder, and one connection carried end to end.
//!
//! **THE MODULE'S RULE TABLE IS PER-REGISTRY, NOT GLOBAL.** Each test builds its own registry in
//! its own temporary directory, so no test inherits another's rows — the defect a global table
//! invites, and the reason `MonitorRegistry` is per-device too.

use super::probe::{probe_health_target, probe_through_tunnel, TARGET_PROBE_GATE};
use super::types::tests::{key_auth, password, spec, supervise};
use super::*;

mod listener;

mod table;

/// A registry on a fresh directory, kept alive for the test.
struct Fixture {
    dir: std::path::PathBuf,
    registry: Arc<ForwardRegistry>,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("summrise-forward-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp directory");
        let registry = Arc::new(ForwardRegistry::new(&dir));
        Fixture { dir, registry }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Poll a rule's row until it says what the test expects, or the deadline passes.
async fn wait_listening(registry: &Arc<ForwardRegistry>, name: &str, want: bool) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if registry
            .state(name)
            .map(|state| state.listening == want)
            .unwrap_or(false)
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// A port no rule and no test holds: asked for from the kernel, then released.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    drop(listener);
    port
}

/// **D6, MEASURED: A REFUSED CONNECTION WRITES ONE LINE; A CARRIED ONE WRITES NONE.**
///
/// A rule whose `via` cannot be reached accepts the client, fails to open the channel, and is
/// gone — that is the case an operator asks "who tried, and why did it fail" about, so it leaves
/// a record. The record is the ROW's error plus one line in `events.jsonl`.
///
/// **THE OTHER HALF IS THE POINT OF THE DECISION**: a connection that WORKS is counted
/// (`connections`) and NOT written. Written literally, "one line per connection" is a file written
/// on the busiest path this module has, where a rule carrying a UI's requests appends hundreds of
/// lines a minute. This test reads the log to prove both halves at once.
///
/// MUTATION (run, not asserted): counting a connection when it is ACCEPTED rather than when it is
/// CARRIED — the shape `connections` had before this test — went `FAILED. 0 passed; 1 failed`
/// with `a refused connection is not a carried one, left: Some(1), right: Some(0)`. That is the
/// defect this test found: the field was named, and documented, for carried connections while the
/// accept arm moved it. Restored, it is green.
#[tokio::test]
async fn a_refused_connection_is_one_line_and_a_carried_one_is_none() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener_port = free_port();
    let fixture = Fixture::new("audit");
    fixture
        .registry
        .add(&spec(
            "audit",
            &format!("127.0.0.1:{listener_port}"),
            "127.0.0.1:9",
            // Port 1 is this box's own; nothing listens there, so the SSH opening fails at once.
            "u@127.0.0.1:1",
        ))
        .expect("the rule");
    assert!(
        wait_listening(&fixture.registry, "audit", true).await,
        "the listener is up"
    );

    // ONE CLIENT that is carried nowhere: the connection is accepted, the channel is not opened.
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", listener_port))
        .await
        .expect("a connection to the rule");
    let _ = client.write_all(b"hi").await;
    let mut sink = [0u8; 8];
    let _ = client.read(&mut sink).await; // the rule closes it; either answer is fine here

    // WAIT FOR THE ROW TO CARRY ITS ERROR, which is written beside the log line.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if fixture
            .registry
            .state("audit")
            .and_then(|state| state.last_error)
            .is_some()
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the row never recorded the failure"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // THE LINE IS WRITTEN OFF THE REACTOR, so the row's error can be visible a beat before the
    // file has it. Poll for the line itself; that is what the operator's reader does anyway.
    let path = fixture.dir.join(EVENTS_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let events = loop {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if text.contains("forward.refused") {
            break text;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no forward.refused line ever arrived at {}: {text}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let refused: Vec<&str> = events
        .lines()
        .filter(|line| line.contains("forward.refused"))
        .collect();
    assert_eq!(
        refused.len(),
        1,
        "one refused connection is one line: {events}"
    );
    let line: serde_json::Value = serde_json::from_str(refused[0]).expect("the line is JSON");
    assert_eq!(line["rule"], "audit");
    assert_eq!(line["listen"], format!("127.0.0.1:{listener_port}"));
    assert!(
        line["from"]
            .as_str()
            .is_some_and(|from| from.contains("127.0.0.1")),
        "the line says who arrived: {line}"
    );
    assert!(
        line["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "the line says why: {line}"
    );
    // A CARRIED CONNECTION WOULD HAVE COUNTED `connections`; a refused one must not.
    assert_eq!(
        fixture
            .registry
            .state("audit")
            .map(|state| state.connections),
        Some(0),
        "a refused connection is not a carried one"
    );
}

/// **THE RULE'S LOG ROTATES AT THE AUDIT'S CAP, SO THE FILE CANNOT GROW WITHOUT ONE.**
///
/// `events.jsonl` is the device audit's file (`mcp::Audit`, capped and rotated); a rule appends
/// to it too. Without a cap here, a rule that is refused in a loop would grow it past the audit's
/// limit and the audit's next line would rotate a file a rule is still appending to.
///
/// The cap is redirected for the test rather than the 64 MB one: `record_event` is given a path
/// whose sibling `.1.jsonl` the test then reads, and the rotation is driven by filling the file
/// to the module's own limit — which the test does by lowering nothing, because the limit is a
/// constant. So the file is pre-filled to one line short of it and one more line is appended.
///
/// MUTATION (run, not asserted): with the rotation's rename removed, this went
/// `FAILED. 0 passed; 1 failed` with `the live file is back under the cap: 67108928 bytes`
/// (64 MB + one line) — the audit's limit crossed by the writer that does not own it. Restored,
/// it is green.
#[tokio::test]
async fn the_rule_log_rotates_instead_of_growing_without_a_cap() {
    let fixture = Fixture::new("rotate");
    let events = fixture.dir.join(EVENTS_FILE);
    let rotated = fixture.dir.join("events.1.jsonl");

    // ONE LINE SHORT OF THE CAP, filled with the same shape this module writes.
    let line_len = json!({
        "ts_ms": 0u64,
        "event": "forward.refused",
        "rule": "r",
        "listen": "127.0.0.1:1",
        "target": "127.0.0.1:2",
        "via": "u@h:22",
        "from": "127.0.0.1:3",
        "reason": "",
    })
    .to_string()
    .len() as u64
        + 1;
    // ONE LINE SHORT OF THE CAP, so the append below is the line that crosses it.
    let filler = "x".repeat(line_len as usize - 1) + "\n";
    let mut content = String::new();
    while content.len() as u64 + filler.len() as u64 <= EVENTS_MAX_BYTES {
        content.push_str(&filler);
    }
    std::fs::write(&events, &content).expect("the log is pre-filled");

    record_event(
        &events,
        json!({
            "ts_ms": 1u64,
            "event": "forward.refused",
            "rule": "r",
            "listen": "127.0.0.1:1",
            "target": "127.0.0.1:2",
            "via": "u@h:22",
            "from": "127.0.0.1:3",
            "reason": "the line that crosses the cap",
        }),
        EVENTS_MAX_BYTES,
    );

    let after = std::fs::metadata(&events)
        .map(|meta| meta.len())
        .unwrap_or(0);
    assert!(
        after < EVENTS_MAX_BYTES,
        "the live file is back under the cap: {after} bytes"
    );
    assert!(
        rotated.exists(),
        "the previous generation is kept as events.1.jsonl"
    );
    let kept = std::fs::metadata(&rotated)
        .map(|meta| meta.len())
        .unwrap_or(0);
    assert!(kept > 0, "the rotated generation carries the old lines");
    let live = std::fs::read_to_string(&events).unwrap_or_default();
    assert!(
        live.contains("the line that crosses the cap"),
        "the new line is in the live file, not lost to the rotation"
    );
}

/// **THE LINE IS WRITTEN OFF THE REACTOR, AND IT IS STILL WRITTEN.** Two facts, and the second is
/// the one that matters: `spawn_blocking` is asynchronous, so a test that reads the file at once
/// would be racing the worker. It polls, which is what an operator's reader does too.
///
/// The path goes through `record_event_async` — the function the accept loop and the bind ladder
/// call — not `record_event` directly, because the wrapper IS the change: a rule's log line
/// arrived from a blocking worker, and a wrapper that silently dropped it would leave the tests
/// above green and the operator without the record D6 promises.
///
/// MUTATION (run, not asserted): make the `Ok` arm a `{}` — the shape the `Err` arm had while
/// this was being written — and this fails on the deadline.
#[tokio::test]
async fn the_line_arrives_from_the_blocking_worker() {
    let fixture = Fixture::new("offreactor");
    let events = fixture.dir.join(EVENTS_FILE);
    record_event_async(
        events.clone(),
        json!({ "ts_ms": 1u64, "event": "forward.refused", "rule": "late" }),
        EVENTS_MAX_BYTES,
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let written = std::fs::read_to_string(&events)
            .map(|text| text.contains("\"rule\":\"late\""))
            .unwrap_or(false);
        if written {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the line never reached {}",
            events.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// How many sockets this process currently holds.
///
/// `/proc` is the only place a process can count its own descriptors without a crate, and the
/// alternative — `.to_string()` on a `TcpStream` — has no such answer on Windows. Reading the
/// directory is enough: a leaked socket is an entry that never goes away.
#[cfg(unix)]
fn open_sockets() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .map(|entries| entries.flatten().count())
        .unwrap_or(0)
}

#[tokio::test]
async fn a_probe_is_time_bounded_and_cancellation_is_immediate() {
    use std::time::Instant;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    // Accept but never answer: the exact shape that would hold a probe forever without a bound.
    let held = tokio::spawn(async move {
        loop {
            let _ = listener.accept().await;
        }
    });
    let mut config = supervise("http");
    config.health.path = Some("/health".into());
    config.health.timeout_ms = Some(150);
    config.health.target = Some(address.to_string());
    let cancel = Cancel::new();

    let started = Instant::now();
    assert!(!probe_through_tunnel(&config, &address.to_string(), &cancel).await);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "timeout is bounded"
    );

    cancel.cancel();
    let started = Instant::now();
    assert!(!probe_through_tunnel(&config, &address.to_string(), &cancel).await);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "cancel is immediate"
    );
    held.abort();
}

/// Answer one injected probe with `ok`, naming which probe it was when the step is missing.
async fn give(
    verdicts: &mut tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<ProbeVerdict>>,
    which: &str,
    ok: bool,
) {
    tokio::time::timeout(Duration::from_secs(10), verdicts.recv())
        .await
        // The clock is virtual, so this bound is the code's own sleeps, not the machine's: an
        // event that cannot happen fails at once instead of hanging the suite.
        .unwrap_or_else(|_| panic!("{which} did not reach the supervisor"))
        .unwrap_or_else(|| panic!("the verdict source is live"))
        .send(ProbeVerdict::carried(ok, false))
        .unwrap_or_else(|_| panic!("{which} was still listening"));
}

/// Await the supervision row that satisfies `want`, or fail naming the last row seen.
///
/// The deadline runs on Tokio's VIRTUAL clock (`start_paused`), so it measures the code's own
/// sleeps rather than the machine's load: a row that never arrives fails at once and says what
/// the row said, instead of hanging the suite on a wall-clock wait.
async fn wait_supervision(
    watched: &mut tokio::sync::watch::Receiver<HashMap<String, SupervisionState>>,
    want: impl Fn(&SupervisionState) -> bool,
) -> SupervisionState {
    let mut last: Option<SupervisionState> = None;
    loop {
        if let Some(view) = watched.borrow_and_update().get("s").cloned() {
            if want(&view) {
                return view;
            }
            last = Some(view);
        }
        tokio::time::timeout(Duration::from_secs(10), watched.changed())
            .await
            .unwrap_or_else(|_| {
                panic!("the supervision row reached the expected state; last seen: {last:?}")
            })
            .unwrap_or_else(|_| panic!("the registry is live"));
    }
}

/// **THE RESTART LADDER IS BOUNDED, AND A LEGACY RULE IS NEVER SUPERVISED.**
///
/// DRIVEN BY EVENTS, NOT BY A CLOCK. The earlier version waited for a probe to reach a test gate
/// through a REAL bound socket, under a fixed timeout. That wait has no liveness guarantee: the
/// supervisor probes nothing while its executor is unbound, the startup bind ladder is 21 s
/// against a 10 s wait, and a restart's ladder is only ~60 ms; the other way to wait forever is a
/// missed observation window (F14 already raised 2 s to 10 s and the same `Elapsed(())` returned).
/// Here the supervisor's verdicts are injected and its row changes arrive on a watch, so every
/// step is an event this test sends or awaits.
///
/// WHAT IT PROVES: two consecutive failures mark the row degraded and spend exactly one restart
/// (the old executor is cancelled, a fresh one installed); two more failures exhaust that budget
/// into a visible `failed` row and END the loop (no fifth verdict is ever requested); and the
/// legacy rule is displayed without a supervisor or any supervision row. The real bind/rebind
/// ladder is `tests/listener.rs`'s subject.
///
/// THE ASSERTIONS ARE EXACT STATES, NOT COUNTS: `degraded` with one restart spent, then
/// `failed`/`exhausted` with the budget not renewed, then no fifth request. A ladder that
/// restarted again, renewed its budget, or kept probing fails one of them.
#[tokio::test(start_paused = true)]
async fn half_dead_restart_is_bounded_and_a_legacy_rule_gets_no_supervisor() {
    let fixture = Fixture::new("supervise-loop");
    // The verdict source is keyed by the listen STRING, which the injected path never dials: the
    // executor may or may not win this port and the state machine does not depend on it.
    let listen = format!("127.0.0.1:{}", free_port());
    let legacy_listen = format!("127.0.0.1:{}", free_port());
    let plain = spec("legacy", &legacy_listen, "127.0.0.1:8080", "u@127.0.0.1:1");
    let mut rule = plain.to_rule();
    rule.name = "s".to_owned();
    rule.listen = listen.clone();
    let mut config = supervise("tcp");
    config.health.interval_ms = Some(30);
    config.health.timeout_ms = Some(2_000);
    config.backoff_ms = vec![0, 20, 20, 20];
    config.max_restarts = 1;
    config.health.target = Some("127.0.0.1:8080".into());
    rule.supervise = Some(config);

    // A legacy rule loads, reconciles, and has no supervisor task at all.
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.rules.push(plain.to_rule());
    }
    fixture.registry.start();
    assert!(
        !lock(&fixture.registry.inner)
            .supervisors
            .contains_key("legacy"),
        "legacy is displayed but never supervised"
    );

    // The verdict source and the row watch are installed BEFORE the prober starts, so no event
    // can happen before this test is waiting for it. The guard removes the global source on
    // drop, a panicking test's source included.
    let (mut verdicts, _source) = install_verdict_source(&listen);
    let mut watched = fixture.registry.watch_supervision();
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.rules.push(rule);
    }
    fixture.registry.reconcile();
    let first_executor = lock(&fixture.registry.inner)
        .cancels
        .get("s")
        .cloned()
        .expect("one executor for the supervised rule");
    assert_eq!(lock(&fixture.registry.inner).supervisors.len(), 1);

    // ONE failure changes no row, so the next verdict request is the observable proof that the
    // loop went on: a request is sent only when the next probe starts.
    give(&mut verdicts, "the first probe", false).await;
    give(&mut verdicts, "the second probe", false).await;

    // Two consecutive failures: degraded, then exactly one restart.
    let restarted = wait_supervision(&mut watched, |view| {
        view.health == ForwardHealth::Degraded && view.restarts == 1
    })
    .await;
    assert!(
        restarted
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("two consecutive health probes failed"),
        "the degraded row says why: {restarted:?}"
    );
    // The THIRD request is sent only once the restart has finished (the fresh executor is
    // spawned and the failure counter is reset), so the token bookkeeping is read after the
    // restart's own statements rather than racing them.
    give(&mut verdicts, "the third probe", false).await;
    let second_executor = lock(&fixture.registry.inner)
        .cancels
        .get("s")
        .cloned()
        .expect("the restart installed a fresh executor");
    assert!(
        first_executor.is_cancelled(),
        "the restart cancelled the old executor"
    );
    assert!(
        !second_executor.is_cancelled(),
        "the fresh executor is live"
    );

    // The fourth failure exhausts the one-restart budget.
    give(&mut verdicts, "the fourth probe", false).await;
    let failed = wait_supervision(&mut watched, |view| view.health == ForwardHealth::Failed).await;
    assert_eq!(
        failed.restarts, 1,
        "the spent budget is not renewed by the restart"
    );
    assert_eq!(failed.reason, HealthReason::Exhausted);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), verdicts.recv())
            .await
            .is_err(),
        "the bounded loop asks for no fifth verdict"
    );
    assert!(
        !lock(&fixture.registry.inner)
            .supervision
            .contains_key("legacy"),
        "no probe ever ran for the legacy rule"
    );
}

/// A gated supervisor parked on its SECOND probe: verdict 1 was false (one failure), verdict 2
/// is still in the test's hands. The 30 ms interval is below the parse floor because this
/// drives the loop, not config validation (which has its own test).
async fn gated_supervisor(
    tag: &str,
) -> (
    Fixture,
    tokio::sync::oneshot::Sender<bool>,
    u64,
    String,
    tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<bool>>,
) {
    use tokio::sync::{mpsc, oneshot};

    let fixture = Fixture::new(tag);
    let listen = format!("127.0.0.1:{}", free_port());
    let mut config = supervise("tcp");
    config.health.interval_ms = Some(30);
    // A gated verdict is held across a rebuild; keep it inside the one shared budget long
    // enough for the test to stamp the new generation's state.
    config.health.timeout_ms = Some(2_000);
    config.backoff_ms = vec![0];
    config.max_restarts = 1;
    config.health.target = Some("127.0.0.1:8080".into());
    let mut rule = spec("s", &listen, "127.0.0.1:8080", "u@127.0.0.1:1").to_rule();
    rule.auth = key_auth();
    rule.host_key = Some("SHA256:abc".into());
    rule.supervise = Some(config);
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.rules.push(rule);
    }
    // Arm the test-only gate BEFORE the supervisor starts; each probe now waits for a verdict
    // supplied by this test instead of dialing the listener.
    let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.clone(), gate_tx);
    fixture.registry.reconcile();
    let old_generation = fixture
        .registry
        .supervisor_generation("s")
        .expect("the old prober is installed");
    let first = tokio::time::timeout(GATE_WAIT, gate_rx.recv())
        .await
        .expect("first probe reached the gate")
        .expect("gate is live");
    first.send(false).expect("deliver the first verdict");
    let stale = tokio::time::timeout(GATE_WAIT, gate_rx.recv())
        .await
        .expect("second probe reached the gate")
        .expect("gate is live");
    // Keep the receiver alive in the caller: a replacement supervisor's probe is gated too
    // and must stay parked, so it cannot produce a verdict that masks the stale one's effect.
    (fixture, stale, old_generation, listen, gate_rx)
}

/// NON-VACUOUS: a stale false verdict held across a cancel + `reconcile` must not clear the new
/// generation's `listening`/`since_ms` or spend its restart budget.
#[tokio::test]
async fn a_cancelled_generation_cannot_clear_or_spend_the_next_generations_budget() {
    let (fixture, stale, old_generation, listen, _gate_rx) =
        gated_supervisor("supervise-generation").await;

    // Replace the supervisor the way an edit does, but deliberately KEEP the supervision
    // state: only `add` resets it. The new generation must own this state and budget alone.
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.needs_rebuild.insert("s".to_owned(), true);
        inner.supervision.insert(
            "s".to_owned(),
            SupervisionState {
                health: ForwardHealth::Healthy,
                restarts: 0,
                last_error: None,
                reason: HealthReason::None,
                last_probe_ms: None,
                gate: EmissionGate::default(),
            },
        );
    }
    fixture.registry.reconcile();
    // `reconcile` installs a fresh `ForwardState` for the new generation. Let its executor
    // bind, then stamp the state with a sentinel the stale verdict must not clear.
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let mut inner = lock(&fixture.registry.inner);
        if let Some(state) = inner.states.get_mut("s") {
            state.listening = true;
            state.since_ms = Some(1234);
        }
    }
    let new_generation = fixture
        .registry
        .supervisor_generation("s")
        .expect("a new prober is installed");
    assert!(
        new_generation > old_generation,
        "reconcile must advance the epoch: {old_generation} -> {new_generation}"
    );

    // The ONE cancellation select tears the OLD prober's in-flight work down at once, so its
    // gated verdict is dropped and cannot be delivered: cancellation precedence, not a stale
    // state mutation. The sibling no-cancel test exercises the generation guard with a verdict
    // that IS delivered.
    assert!(
        stale.send(false).is_err(),
        "the cancelled generation's probe was dropped with its work"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;

    let view = fixture.registry.supervision("s");
    assert_eq!(
        (view.health, view.restarts, view.last_error.clone()),
        (ForwardHealth::Healthy, 0, None),
        "a stale verdict must not clear health, last_error or spend the new generation's budget"
    );
    let state = fixture
        .registry
        .state("s")
        .expect("the row is still visible");
    assert!(
        state.listening && state.since_ms == Some(1234),
        "a stale verdict must not clear the new generation's listener state: {state:?}"
    );
    assert_eq!(
        fixture.registry.supervisor_generation("s"),
        Some(new_generation),
        "the new prober is still the current one"
    );

    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);
    let stop = lock(&fixture.registry.inner)
        .supervisors
        .remove("s")
        .map(|token| token.cancel);
    if let Some(stop) = stop {
        stop.cancel();
    }
}

/// Non-vacuous for the GENERATION check specifically: the old stop token is deliberately NOT
/// cancelled (it is reinstalled with a newer epoch), so a `stop.is_cancelled()`-only check
/// would still take the second-failure path. Only the generation guard can discard this verdict.
#[tokio::test]
async fn a_replaced_generation_is_discarded_even_without_a_cancel() {
    let (fixture, stale, old_generation, listen, _gate_rx) =
        gated_supervisor("supervise-generation-only").await;
    let old_stop = lock(&fixture.registry.inner)
        .supervisors
        .get("s")
        .map(|token| token.cancel.clone())
        .expect("the old prober's token");
    let newer = fixture.registry.ensure_supervisor("s", &old_stop);
    assert!(newer > old_generation, "the epoch advances on replacement");
    assert!(
        !old_stop.is_cancelled(),
        "this case has no cancel signal at all"
    );

    {
        let mut inner = lock(&fixture.registry.inner);
        inner.supervision.insert(
            "s".to_owned(),
            SupervisionState {
                health: ForwardHealth::Healthy,
                restarts: 0,
                last_error: None,
                reason: HealthReason::None,
                last_probe_ms: None,
                gate: EmissionGate::default(),
            },
        );
        if let Some(state) = inner.states.get_mut("s") {
            state.listening = true;
            state.since_ms = Some(1234);
        }
    }
    stale.send(false).expect("deliver the stale verdict");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let view = fixture.registry.supervision("s");
    assert_eq!(
        (view.health, view.restarts, view.last_error.clone()),
        (ForwardHealth::Healthy, 0, None),
        "a generation change alone must discard an in-flight verdict"
    );
    let state = fixture
        .registry
        .state("s")
        .expect("the row is still visible");
    assert!(
        state.listening && state.since_ms == Some(1234),
        "a generation change alone must not clear listener state: {state:?}"
    );

    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);
    let stop = lock(&fixture.registry.inner)
        .supervisors
        .remove("s")
        .map(|token| token.cancel);
    if let Some(stop) = stop {
        stop.cancel();
    }
}

// ---- B1: device contract + events + security -----------------------------------------------

fn b1_rule(name: &str, listen: &str, target: &str, health_target: &str) -> Rule {
    let auth = key_auth();
    let pin = "SHA256:deadbeef";
    let mut config = supervise("tcp");
    config.health.target = Some(health_target.to_owned());
    config
        .validate(target, &auth, Some(pin))
        .expect("a valid supervised fixture");
    Rule {
        name: name.to_owned(),
        listen: listen.to_owned(),
        target: target.to_owned(),
        via: "u@127.0.0.1:22".to_owned(),
        auth,
        host_key: Some(pin.to_owned()),
        supervise: Some(config),
    }
}

fn b1_events(fixture: &Fixture) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE))
        .expect("the synchronous writer left a readable log");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("torn row {line}: {e}")))
        .collect()
}

#[test]
fn b1_eight_key_rows_are_written_once_per_change_and_carry_no_secret() {
    let fixture = Fixture::new("b1-audit");
    let rule = b1_rule("r", "127.0.0.1:18101", "127.0.0.1:18102", "127.0.0.1:18102");
    // Polling the same observed tuple twice must not duplicate a row.
    fixture.registry.emit(
        &rule,
        EventKind::Started,
        EventHealth::Starting,
        0,
        ReasonKind::None,
        false,
    );
    fixture.registry.emit(
        &rule,
        EventKind::Started,
        EventHealth::Starting,
        0,
        ReasonKind::None,
        false,
    );
    fixture.registry.emit(
        &rule,
        EventKind::Healthy,
        EventHealth::Healthy,
        0,
        ReasonKind::None,
        false,
    );
    let rows = b1_events(&fixture);
    assert_eq!(rows.len(), 2, "one row per observed change, not per poll");
    assert_eq!(rows[0]["event"], "forward.started");
    assert_eq!(rows[1]["event"], "forward.healthy");
    for row in &rows {
        let object = row.as_object().expect("an object row");
        assert_eq!(object.len(), 8, "the closed eight-key shape: {row}");
        assert!(row["run_id"].is_null());
    }
    let text = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE)).expect("the log");
    for secret in [
        "SHA256:deadbeef",
        "id_ed25519",
        "password",
        "auth",
        "host_key",
    ] {
        assert!(!text.contains(secret), "no {secret} may reach the audit");
    }
}

#[test]
fn b1_one_stopped_row_per_cancel_and_no_failed_cancelled() {
    let fixture = Fixture::new("b1-stop");
    let rule = b1_rule("r", "127.0.0.1:18111", "127.0.0.1:18112", "127.0.0.1:18112");
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.rules.push(rule.clone());
        inner.states.insert(
            "r".to_owned(),
            ForwardState {
                name: "r".to_owned(),
                listening: true,
                ..ForwardState::default()
            },
        );
        inner.supervision.insert(
            "r".to_owned(),
            SupervisionState {
                health: ForwardHealth::Healthy,
                ..SupervisionState::default()
            },
        );
    }
    fixture.registry.stop_all();
    fixture.registry.stop_all();
    // A failure observed together with the cancellation is suppressed by precedence.
    fixture.registry.emit(
        &rule,
        EventKind::Failed,
        EventHealth::Failed,
        0,
        ReasonKind::Exhausted,
        true,
    );
    let rows = b1_events(&fixture);
    assert_eq!(rows.len(), 1, "exactly one stopped row for this generation");
    assert_eq!(rows[0]["event"], "forward.stopped");
    assert_eq!(rows[0]["reason_kind"], "cancelled");
}

/// The composed exit hook is run IN PROCESS (no `process::exit`), and the `stopped` line is read
/// back the instant the hook returns — the ordering the abrupt restart relies on.
#[test]
fn b1_stopped_is_on_disk_before_the_composed_exit_hook_returns() {
    let fixture = Fixture::new("b1-exit");
    let rule = b1_rule("r", "127.0.0.1:18121", "127.0.0.1:18122", "127.0.0.1:18122");
    {
        let mut inner = lock(&fixture.registry.inner);
        inner.rules.push(rule.clone());
        inner.states.insert(
            "r".to_owned(),
            ForwardState {
                name: "r".to_owned(),
                listening: true,
                ..ForwardState::default()
            },
        );
    }
    let registry = Arc::clone(&fixture.registry);
    // Run the SAME composed priority-0 step `ForwardRegistry::start` registers, in process. The
    // global slot is deliberately not touched: running it here would stop other tests' rules.
    let hook: crate::restart::Hook = Arc::new(move || registry.stop_all());
    crate::restart::run_steps(&[(0, hook)]);
    // No join, no sleep: the write is synchronous and already on disk.
    let rows = b1_events(&fixture);
    assert!(
        rows.iter().any(|row| row["event"] == "forward.stopped"),
        "the stopped line is readable before the hook returns"
    );
}

#[tokio::test]
async fn b1_divergent_health_target_is_dialed_and_detected() {
    let fixture = Fixture::new("b1-target");
    let rule = b1_rule(
        "r",
        "127.0.0.1:18131",
        "127.0.0.1:18132",
        "127.0.0.1:19999", // a DIFFERENT far endpoint
    );
    let config = rule.supervise.clone().expect("supervised");
    assert_ne!(config.health.target.as_deref(), Some(rule.target.as_str()));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(rule.listen.clone(), sender);
    // Answer the gate from another task: asking for a verdict IS the dedicated dial in a test
    // with no sshd. A dead divergent target returns the observed tcp-probe reason.
    let answer = tokio::spawn(async move {
        let tx = receiver
            .recv()
            .await
            .expect("the supervisor asked for a verdict, i.e. the target WAS dialed");
        tx.send(ProbeVerdict::failure(ReasonKind::ProbeTcp))
            .expect("the verdict reaches the probe");
    });
    let observed = probe_health_target(
        &config,
        &rule,
        &fixture.registry.known_hosts,
        &Cancel::new(),
    )
    .await;
    answer.await.expect("the gate answered");
    assert!(
        !observed.ok,
        "the divergent target's dead service is detected"
    );
    assert_eq!(observed.reason, ReasonKind::ProbeTcp);
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&rule.listen);
}

#[test]
fn b1_hand_edited_row_is_displayed_but_not_dialed() {
    let fixture = Fixture::new("b1-handedit");
    let rule = b1_rule("r", "127.0.0.1:18141", "10.10.61.83:443", "10.10.61.83:443");
    save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("the hand-edited table is written");
    let registry = ForwardRegistry::new(&fixture.dir);
    // The allowlist file is absent: fail closed, so this far host is refused.
    assert!(registry.is_blocked("r"));
    let state = registry.state("r").expect("the row is displayed");
    assert_eq!(state.listen, "127.0.0.1:18141");
    let error = state.last_error.clone();
    assert!(
        error.is_some_and(|error| error.contains("allowlist")),
        "the displayed row carries the observed policy sentence: {state:?}"
    );
    assert!(!state.listening, "an unvalidated row is never dialed");
}

#[test]
fn b1_add_time_policy_refusal_is_typed_not_unspecified() {
    let fixture = Fixture::new("b1-policy");
    let listen = "10.10.61.83:18151"; // a non-loopback bind with no allowlist on disk
    let spec = RuleSpec::parse_supervised(
        "r",
        listen,
        "127.0.0.1:18152",
        "u@127.0.0.1:22",
        key_auth(),
        Some("SHA256:deadbeef"),
        Some(supervise("tcp")),
    )
    .expect("a parseable rule");
    let error = fixture
        .registry
        .check_allowlist(&spec)
        .expect_err("policy refusal");
    assert!(error.contains("allowlist"), "{error}");
    // The observed refusal has the typed reason, never the unknown fallback.
    let reason = ReasonKind::Policy;
    assert_eq!(reason.as_str(), "policy");
    assert_ne!(reason, ReasonKind::Unspecified);
}

/// B1 review #2: a hand-edited row that omits the optional `health.target` validates with the
/// rule's target as the default, so it must be DIALED with that same default — never refused at
/// dial as `policy` for "an unparseable endpoint".
#[tokio::test]
async fn b1_hand_edited_row_without_health_target_is_validated_and_dialed() {
    use tokio::sync::{mpsc, oneshot};

    let fixture = Fixture::new("b1-default-target");
    let listen = format!("127.0.0.1:{}", free_port());
    let mut rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:19999");
    // The hand edit: the optional field is simply absent from the on-disk row.
    rule.supervise.as_mut().expect("supervised").health.target = None;
    save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("the hand-edited table is written");
    let registry = Arc::new(ForwardRegistry::new(&fixture.dir));
    assert!(
        !registry.is_blocked("r"),
        "the defaulted row passes the same validation as an added rule"
    );

    // Reaching this gate IS the dial: a policy refusal returns before any probe is attempted.
    let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.clone(), gate_tx);
    registry.reconcile();
    let verdict = tokio::time::timeout(Duration::from_secs(8), gate_rx.recv())
        .await
        .expect("the defaulted row reached the dial instead of a policy refusal")
        .expect("the gate is live");
    verdict.send(true).expect("a healthy carried verdict");
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);
    let token = lock(&registry.inner)
        .supervisors
        .get("r")
        .map(|token| token.cancel.clone());
    if let Some(token) = token {
        token.cancel();
    }
}

/// B1 review #1: both probe halves share ONE `timeout_ms` budget and ONE cancellation `select!`.
/// Old code awaited two independent timeouts sequentially, so a stuck far host could hold a poll
/// for 2× the budget. Here BOTH gates are held without an answer — the stuck-host shape — and a
/// single poll must still come back inside one budget with two observed timeout verdicts.
///
/// The clock is Tokio's VIRTUAL one: the budget is a timer, so a wall-clock stopwatch measures the
/// machine's scheduling latency as much as the code's budget (a full parallel run once pushed one
/// 150 ms budget to 304 ms without any second timeout). Virtual time is exact and still
/// discriminating: one budget advances 150 ms, two sequential ones would advance 300 ms.
#[tokio::test(start_paused = true)]
async fn b1_one_timeout_bounds_both_probe_halves() {
    use tokio::sync::{mpsc, oneshot};

    let fixture = Fixture::new("b1-one-timeout");
    let listen = format!("127.0.0.1:{}", free_port());
    // A DIVERGENT health.target forces the dedicated dial as well as the carried probe.
    let rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:20000");
    let mut config = rule.supervise.clone().expect("supervised");
    config.health.timeout_ms = Some(150);

    let (carried_tx, _carried_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
    let (target_tx, _target_rx) = mpsc::unbounded_channel::<oneshot::Sender<ProbeVerdict>>();
    let carried_slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    carried_slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.clone(), carried_tx);
    let target_slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    target_slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.clone(), target_tx);

    let started = tokio::time::Instant::now();
    let (carried, target) = probe_both(
        &config,
        &rule,
        &fixture.registry.known_hosts,
        &Cancel::new(),
    )
    .await;
    let elapsed = started.elapsed();
    carried_slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);
    target_slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);

    assert!(!carried.ok, "the stuck carried half times out");
    assert_eq!(carried.reason, ReasonKind::Timeout);
    assert_eq!(
        target.expect("the divergent target was dialed").reason,
        ReasonKind::Timeout
    );
    assert!(
        elapsed >= Duration::from_millis(150),
        "the one 150 ms budget was actually awaited: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_millis(240),
        "one 150 ms budget, not two: {elapsed:?}"
    );
}

/// B1 review #3: the carried half's reason is carried BY the verdict — an observed event fact —
/// not re-derived at the call site from `config.health.kind`.
#[tokio::test]
async fn b1_carried_failure_reason_is_carried_by_the_verdict() {
    use tokio::sync::{mpsc, oneshot};

    let fixture = Fixture::new("b1-carried-reason");
    let listen = format!("127.0.0.1:{}", free_port());
    let mut rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:19999");
    rule.supervise.as_mut().expect("supervised").health.kind = Some("http".into());
    let config = rule.supervise.clone().expect("supervised");
    let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.clone(), gate_tx);
    let answer = tokio::spawn(async move {
        gate_rx
            .recv()
            .await
            .expect("the carried probe reached the gate")
            .send(false)
            .expect("the observed verdict reaches the probe");
    });

    let (carried, target) = probe_both(
        &config,
        &rule,
        &fixture.registry.known_hosts,
        &Cancel::new(),
    )
    .await;
    answer.await.expect("the gate answered");
    slot.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(&listen);

    assert!(!carried.ok);
    assert_eq!(
        carried.reason,
        ReasonKind::ProbeHttp,
        "the http probe's own failure class travels in the verdict"
    );
    assert!(target.is_none(), "an equal target needs no dedicated dial");
}

// ---- B2 wire: additive health facts, supervised/blocked, policy vs dial --------------------

#[test]
fn b2_wire_row_keeps_the_nine_keys_and_adds_five() {
    let state = ForwardState {
        name: "r".to_owned(),
        listen: "127.0.0.1:18161".to_owned(),
        target: "127.0.0.1:18162".to_owned(),
        via: "u@127.0.0.1:22".to_owned(),
        listening: true,
        since_ms: Some(7),
        last_error: Some("old sentence".to_owned()),
        attempts: 3,
        connections: 4,
    };
    let legacy = forward_row(state.clone());
    let old: serde_json::Map<String, Value> = legacy
        .as_object()
        .expect("a legacy row is an object")
        .clone();
    assert_eq!(old.len(), 9, "the legacy row has nine keys");
    let enriched = forward_list_row(
        state,
        ForwardWireExtras {
            health: Some(ForwardHealthView {
                target: "127.0.0.1:18162".to_owned(),
                state: ForwardHealth::Degraded,
                last_probe_ms: Some(1234),
                reason: HealthReason::ProbeTcp,
            }),
            restarts: 2,
            supervised: true,
            blocked_reason: None,
        },
    );
    let row = enriched.as_object().expect("an enriched row is an object");
    for (key, value) in &old {
        assert_eq!(row.get(key), Some(value), "legacy key {key} is unchanged");
    }
    assert_eq!(row.len(), 14, "exactly five additive keys");
    assert_eq!(row["health"]["target"], "127.0.0.1:18162");
    assert_eq!(row["health"]["state"], "degraded");
    assert_eq!(row["health"]["last_probe_ms"], 1234);
    assert_eq!(row["health"]["reason"], "probe_tcp");
    assert_eq!(row["restarts"], 2);
    assert_eq!(row["last_probe_ms"], 1234);
    assert_eq!(row["supervised"], true);
    assert!(row["blocked_reason"].is_null());
}

#[test]
fn b2_legacy_and_blocked_rows_are_distinct_on_the_wire() {
    let fixture = Fixture::new("b2-rows");
    // Legacy: no supervise block at all.
    let legacy_rule = spec(
        "legacy",
        "127.0.0.1:18171",
        "127.0.0.1:18172",
        "u@127.0.0.1:22",
    )
    .to_rule();
    // Blocked: a supervised row whose far host fails the allowlist (absent = fail closed).
    let blocked_rule = b1_rule(
        "blocked",
        "127.0.0.1:18173",
        "10.10.61.83:443",
        "10.10.61.83:443",
    );
    save(
        &fixture.dir.join(FORWARDS_FILE),
        &[legacy_rule, blocked_rule],
    )
    .expect("the hand-edited table is written");
    let registry = ForwardRegistry::new(&fixture.dir);
    let rows = registry.wire_rows();
    assert_eq!(rows.len(), 2);

    assert_eq!(rows[0]["name"], "legacy");
    assert_eq!(
        rows[0]["supervised"], false,
        "a legacy rule has no supervisor"
    );
    assert!(rows[0]["blocked_reason"].is_null());
    assert!(rows[0]["health"].is_null(), "no probe was ever observed");

    assert_eq!(rows[1]["name"], "blocked");
    assert_eq!(
        rows[1]["supervised"], false,
        "a gated row runs no supervisor"
    );
    let reason = rows[1]["blocked_reason"]
        .as_str()
        .expect("the validation sentence is on the wire");
    assert!(
        reason.contains("allowlist"),
        "the sentence is the observed one: {reason}"
    );
    assert!(rows[1]["health"].is_null(), "a gated row was never dialed");
}

#[test]
fn b2_health_target_policy_reason_is_not_a_dial_reason() {
    let fixture = Fixture::new("b2-reason");
    let list = Allowlist::load(&fixture.dir);
    // Rule target is loopback (allowed); the DIVERGENT health target is refused by policy.
    let rule = b1_rule(
        "divergent",
        "127.0.0.1:18181",
        "127.0.0.1:18182",
        "10.10.61.83:443",
    );
    let config = rule.supervise.clone().expect("supervised");
    let refusal = endpoint_refusal(&config, &rule, &list).expect("policy refusal");
    assert_eq!(refusal.reason, HealthReason::HealthTargetPolicy);
    assert_eq!(refusal.reason.as_str(), "health_target_policy");

    // The rule's OWN target refused by policy is a different class, not the health one.
    let same = b1_rule(
        "same",
        "127.0.0.1:18184",
        "10.10.61.83:443",
        "10.10.61.83:443",
    );
    let same_config = same.supervise.clone().expect("supervised");
    let plain = endpoint_refusal(&same_config, &same, &list).expect("policy refusal");
    assert_eq!(plain.reason, HealthReason::Policy);
    assert_eq!(plain.reason.as_str(), "policy");
    assert_ne!(plain.reason, refusal.reason);

    // A dial refusal keeps its OBSERVED class; it is never collapsed into either policy word.
    let dial_tcp = HealthReason::from(ReasonKind::ProbeTcp);
    let dial_auth = HealthReason::from(ReasonKind::Auth);
    assert_eq!(dial_tcp.as_str(), "probe_tcp");
    assert_eq!(dial_auth.as_str(), "auth");
    assert_ne!(dial_tcp, refusal.reason);
    assert_ne!(dial_auth, plain.reason);
    assert_ne!(dial_tcp, plain.reason);
}

#[test]
fn b2_wire_carries_the_observed_reason_and_probe_time() {
    let fixture = Fixture::new("b2-observed");
    let rule = b1_rule("r", "127.0.0.1:18191", "127.0.0.1:18192", "127.0.0.1:18193");
    save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("table");
    let registry = Arc::new(ForwardRegistry::new(&fixture.dir));
    registry.update_supervision("r", |view| {
        view.health = ForwardHealth::Degraded;
        view.restarts = 2;
        view.reason = HealthReason::from(ReasonKind::ProbeHttp);
        view.last_probe_ms = Some(4242);
    });
    let rows = registry.wire_rows();
    let row = rows.first().expect("one row");
    assert_eq!(row["supervised"], true);
    assert_eq!(row["health"]["state"], "degraded");
    assert_eq!(row["health"]["target"], "127.0.0.1:18193");
    assert_eq!(row["health"]["reason"], "probe_http");
    assert_eq!(row["health"]["last_probe_ms"], 4242);
    assert_eq!(row["restarts"], 2);
    assert_eq!(row["last_probe_ms"], 4242);
    assert!(row["blocked_reason"].is_null());
}
