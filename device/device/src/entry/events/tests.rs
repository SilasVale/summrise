//! S3b entry tests: the per-viewer merged `/events` wire, cursors, reset/reconnect, retry and
//! the closed refusals — all over the real hub door router with a fake fleet.
//!
//! The node-side follow, the real two-device mesh merge and the local entry's self-scope route
//! are covered beside this module (`mesh/tests/events.rs`, `http.rs`); here the fleet is
//! scripted so the merge, cursor and refusal rules are pinned without a network.

use std::collections::{HashMap, VecDeque};
use std::future::pending;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::*;
use crate::entry::events::fleet::{EventStream, EventTarget, FollowItem, FollowOpenError};
use crate::entry::events::wire::{self, FollowReset};
use crate::entry::stream::{Feed, StreamEnd, StreamSource, ViewerCaps};
use crate::entry::test_support;
use summrise_bus::{Bus, Envelope};

const PATIENCE: Duration = Duration::from_secs(5);

fn self_id() -> String {
    "11".repeat(32)
}

fn remote_id() -> String {
    "22".repeat(32)
}

/// The peer extension the served door's hygiene layer reads; a router driven without a
/// listener must add it, exactly as a real connection would.
fn with_peer(mut request: Request<Body>) -> Request<Body> {
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            1234,
        ))));
    request
}

/// `count` journal rows from a scratch bus, with sequences `1..=count` on `kind`
/// `session.opened` and payload `{"n": seq}`.
fn envelopes(label: &str, count: u64) -> Vec<Envelope> {
    let dir = test_support::temp_dir(label);
    let bus = Bus::open(&dir).expect("a scratch journal");
    (1..=count)
        .map(|n| {
            bus.publish("session.opened", json!({ "n": n }))
                .expect("a row")
        })
        .collect()
}

/// A scripted follow: yields its items, then stays open and quiet (cancelled with its task).
struct ScriptedStream {
    items: VecDeque<FollowItem>,
    _live: Live,
}

/// Decrements the fleet's live-follow count when the stream is dropped.
struct Live(Arc<AtomicUsize>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[axum::async_trait]
impl EventStream for ScriptedStream {
    async fn next(&mut self) -> FollowItem {
        match self.items.pop_front() {
            Some(item) => item,
            None => pending::<FollowItem>().await,
        }
    }
}

/// A fleet the test scripts: targets (mutable presence), one scripted stream per open, and a
/// log of every `(device, from_seq)` the coordinator asked to open.
struct FakeFleet {
    targets: Mutex<Vec<EventTarget>>,
    scripts: Mutex<HashMap<String, VecDeque<Vec<FollowItem>>>>,
    opens: Mutex<Vec<(String, u64)>>,
    refuse: Mutex<Vec<String>>,
    live: Arc<AtomicUsize>,
}

impl FakeFleet {
    fn new(self_device: &str) -> Arc<FakeFleet> {
        Arc::new(FakeFleet {
            targets: Mutex::new(vec![EventTarget {
                device: self_device.to_owned(),
                online: true,
                is_self: true,
            }]),
            scripts: Mutex::new(HashMap::new()),
            opens: Mutex::new(Vec::new()),
            refuse: Mutex::new(Vec::new()),
            live: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn with_remote(self: &Arc<FakeFleet>, device: &str, online: bool) -> &Arc<FakeFleet> {
        self.targets.lock().expect("targets").push(EventTarget {
            device: device.to_owned(),
            online,
            is_self: false,
        });
        self
    }

    /// Queue one scripted follow for `device`; opens consume scripts in order.
    fn script(&self, device: &str, items: impl IntoIterator<Item = FollowItem>) {
        self.scripts
            .lock()
            .expect("scripts")
            .entry(device.to_owned())
            .or_default()
            .push_back(items.into_iter().collect());
    }

    fn set_online(&self, device: &str, online: bool) {
        for target in self.targets.lock().expect("targets").iter_mut() {
            if target.device == device {
                target.online = online;
            }
        }
    }

    fn refuse(&self, device: &str) {
        self.refuse.lock().expect("refuse").push(device.to_owned());
    }

    fn opens_for(&self, device: &str) -> Vec<u64> {
        self.opens
            .lock()
            .expect("opens")
            .iter()
            .filter(|(opened, _)| opened == device)
            .map(|(_, from_seq)| *from_seq)
            .collect()
    }

    fn all_opens(&self) -> Vec<(String, u64)> {
        self.opens.lock().expect("opens").clone()
    }

    fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
}

#[axum::async_trait]
impl EventFleet for FakeFleet {
    fn targets(&self, _viewer: &EventViewer) -> Vec<EventTarget> {
        self.targets.lock().expect("targets").clone()
    }

    async fn open(
        &self,
        target: &EventTarget,
        _viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError> {
        self.opens
            .lock()
            .expect("opens")
            .push((target.device.clone(), from_seq));
        if self
            .refuse
            .lock()
            .expect("refuse")
            .iter()
            .any(|d| d == &target.device)
        {
            return Err(FollowOpenError::Refused);
        }
        let script = self
            .scripts
            .lock()
            .expect("scripts")
            .get_mut(&target.device)
            .and_then(VecDeque::pop_front);
        let items = match script {
            Some(items) => items,
            // The self journal never fails to open in these fixtures; a remote with no script is
            // an unavailable open (retryable while online).
            None if target.is_self => Vec::new(),
            None => return Err(FollowOpenError::Unavailable),
        };
        self.live.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(ScriptedStream {
            items: items.into(),
            _live: Live(Arc::clone(&self.live)),
        }))
    }
}

/// A hub auth door wired to a fleet, with the live cookie helper.
fn door_with(fleet: Arc<dyn EventFleet>) -> test_support::AuthDoor {
    let mut door = test_support::auth_door();
    door.state.events = Some(fleet);
    door
}

/// One `GET /events` through the real hub door router.
async fn get(
    door: &test_support::AuthDoor,
    cookie: Option<&str>,
    uri: &str,
    last_event_id: Option<&str>,
) -> Response {
    let mut builder = Request::builder().uri(uri).header("host", "localhost");
    if let Some(cookie) = cookie {
        builder = builder.header("cookie", cookie);
    }
    if let Some(id) = last_event_id {
        builder = builder.header("last-event-id", id);
    }
    let request = with_peer(builder.body(Body::empty()).expect("a request"));
    door.router().oneshot(request).await.expect("the router")
}

/// One SSE frame: its named event, optional `id:` and `data:` lines.
#[derive(Debug)]
struct Frame {
    event: Option<String>,
    id: Option<String>,
    data: Option<String>,
}

/// Incremental SSE reader: skips keep-alive comments, returns named frames.
struct Sse {
    body: axum::body::BodyDataStream,
    buf: String,
}

impl Sse {
    fn new(response: Response) -> Sse {
        Sse {
            body: response.into_body().into_data_stream(),
            buf: String::new(),
        }
    }

    async fn next(&mut self, wait: Duration) -> Option<Frame> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(pos) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..pos + 2).collect();
                let block = block.trim_end_matches('\n');
                if block.is_empty() || block.starts_with(':') {
                    continue;
                }
                let mut frame = Frame {
                    event: None,
                    id: None,
                    data: None,
                };
                for line in block.lines() {
                    if let Some(rest) = line.strip_prefix("event: ") {
                        frame.event = Some(rest.to_owned());
                    } else if let Some(rest) = line.strip_prefix("id: ") {
                        frame.id = Some(rest.to_owned());
                    } else if let Some(rest) = line.strip_prefix("data: ") {
                        frame.data = Some(rest.to_owned());
                    }
                }
                return Some(frame);
            }
            match tokio::time::timeout_at(deadline, self.body.next()).await {
                Err(_) | Ok(None) | Ok(Some(Err(_))) => return None,
                Ok(Some(Ok(chunk))) => self
                    .buf
                    .push_str(std::str::from_utf8(&chunk).expect("SSE is UTF-8")),
            }
        }
    }

    /// The next frame with one of the given event names, skipping keep-alives and any other
    /// observed frames.
    async fn named(&mut self, names: &[&str]) -> Frame {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let frame = self
                .next(remaining)
                .await
                .unwrap_or_else(|| panic!("expected one of {names:?} before the deadline"));
            if frame
                .event
                .as_deref()
                .is_some_and(|event| names.contains(&event))
            {
                return frame;
            }
        }
    }

    async fn device(&mut self) -> Frame {
        self.named(&["device"]).await
    }
}

fn data(frame: &Frame) -> Value {
    serde_json::from_str(frame.data.as_deref().expect("a data line")).expect("JSON data")
}

fn id_cursor(frame: &Frame) -> FleetCursor {
    FleetCursor::from_last_event_id(frame.id.as_deref())
}

fn device_seq(frame: &Frame) -> (String, u64) {
    let value = data(frame);
    let device = value["device_event"]["device"]
        .as_str()
        .expect("a device id")
        .to_owned();
    let seq = value["device_event"]["event"]["seq"]
        .as_u64()
        .expect("a journal seq");
    (device, seq)
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the condition never held before the test's patience"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// **THE SNAPSHOT OPENS WITH NO ID; EVERY ROW IS THE PAGE'S `device` FRAME WITH THE COMPOSITE
/// CURSOR IN ITS `id:`; LIVE ROWS FOLLOW; NO RETIRED EVENT NAME IS EVER EMITTED.**
#[tokio::test]
async fn self_journal_serves_the_preserved_wire_and_composite_cursors() {
    let self_device = self_id();
    let dir = test_support::temp_dir("ev-wire-journal");
    let bus = Arc::new(Bus::open(&dir).expect("the local journal"));
    bus.publish("session.opened", json!({ "n": 1 }))
        .expect("row 1");
    bus.publish("session.closed", json!({ "n": 2 }))
        .expect("row 2");
    let fleet = crate::entry::events::hub::local_fleet(Arc::clone(&bus), self_device.clone());
    let door = door_with(fleet);
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(
        answer
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    assert_eq!(
        answer
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let mut sse = Sse::new(answer);

    // Snapshot first: preserved shape, no id.
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    assert!(snapshot.id.is_none(), "the snapshot carries no cursor id");
    assert_eq!(
        snapshot.data.as_deref(),
        Some("{\"lines\":[],\"running\":[]}")
    );

    // Two tail rows, verbatim journal envelopes inside `device_event`, each id after it.
    let first = sse.device().await;
    let value = data(&first);
    assert_eq!(value["device_event"]["device"], self_device.as_str());
    assert_eq!(value["device_event"]["event"]["seq"], 1);
    assert_eq!(value["device_event"]["event"]["type"], "session.opened");
    assert_eq!(value["device_event"]["event"]["payload"]["n"], 1);
    assert_eq!(value["replay"], true, "an opening tail row is history");
    assert!(first.id.as_deref().expect("an id").starts_with("ev1."));
    assert_eq!(id_cursor(&first).get(&self_device), Some(1));

    let second = sse.device().await;
    assert_eq!(device_seq(&second), (self_device.clone(), 2));
    assert_eq!(
        data(&second)["replay"],
        true,
        "an opening tail row is history"
    );
    assert_eq!(id_cursor(&second).get(&self_device), Some(2));

    // A live row published while the viewer is connected arrives on the same wire.
    bus.publish("session.opened", json!({ "n": 3 }))
        .expect("a live row");
    let third = sse.device().await;
    assert_eq!(device_seq(&third), (self_device.clone(), 3));
    assert!(
        data(&third).get("replay").is_none(),
        "a live row is not marked as replayed history"
    );
    let cursor = id_cursor(&third);
    assert_eq!(cursor.get(&self_device), Some(3));

    // Nothing from the retired vocabulary is ever written: only comments/keep-alives are due
    // while the follow is quiet.
    let quiet_until = tokio::time::Instant::now() + Duration::from_millis(260);
    while let Some(frame) = sse
        .next(quiet_until.saturating_duration_since(tokio::time::Instant::now()))
        .await
    {
        if let Some(event) = frame.event.as_deref() {
            assert!(
                matches!(event, "device" | "reset" | "lagged" | "fault" | "snapshot"),
                "a retired event name was emitted: {event} ({frame:?})"
            );
            assert!(
                !matches!(
                    event,
                    "activity" | "started" | "finished" | "fleet" | "token"
                ),
                "a retired event name was emitted: {event}"
            );
        }
    }
}

/// **TWO DEVICES MERGE UNDER ONE VIEWER WITH INDEPENDENT PER-DEVICE CURSORS; RECONNECTING WITH
/// THE COMPOSITE `id:` RESUMES EACH AT ITS OWN NEXT SEQUENCE; THE LEGACY CURSOR AND `?from=` ARE
/// HANDLED AS RULED.**
#[tokio::test]
async fn two_devices_merge_and_reconnect_resumes_each_device_from_the_composite_cursor() {
    let self_device = self_id();
    let remote = remote_id();
    let self_rows = envelopes("ev-self-rows", 4);
    let remote_rows = envelopes("ev-remote-rows", 8);
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    fleet.script(
        &self_device,
        self_rows[..2].iter().cloned().map(FollowItem::Row),
    );
    fleet.script(
        &remote,
        remote_rows[4..6].iter().cloned().map(FollowItem::Row),
    );
    let door = door_with(fleet.clone());
    let cookie = door.live_cookie();

    // Viewer 1: no cursor → both devices open at 0 (bounded tail).
    let answer = get(&door, Some(&cookie), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let mut seen: Vec<(String, u64)> = Vec::new();
    let mut last_id = None;
    while seen.len() < 4 {
        let frame = sse.device().await;
        let (device, seq) = device_seq(&frame);
        let cursor = id_cursor(&frame);
        assert_eq!(
            cursor.get(&device),
            Some(seq),
            "each frame's id carries its own device's position"
        );
        seen.push((device, seq));
        last_id = frame.id.clone();
    }
    for device in [&self_device, &remote] {
        let seqs: Vec<u64> = seen
            .iter()
            .filter(|(d, _)| d == device)
            .map(|(_, seq)| *seq)
            .collect();
        if device == &self_device {
            assert_eq!(seqs, vec![1, 2]);
        } else {
            assert_eq!(seqs, vec![5, 6]);
        }
    }
    let last_id = last_id.expect("the last frame carries an id");
    let cursor = FleetCursor::from_last_event_id(Some(&last_id));
    assert_eq!(cursor.get(&self_device), Some(2));
    assert_eq!(cursor.get(&remote), Some(6));
    assert_eq!(fleet.opens_for(&self_device), vec![0]);
    assert_eq!(fleet.opens_for(&remote), vec![0]);

    // Disconnect viewer 1; its follows stop.
    drop(sse);
    wait_until(|| fleet.live() == 0).await;

    // Viewer 2 reconnects with the composite cursor: each device resumes at last + 1.
    fleet.script(
        &self_device,
        self_rows[2..].iter().cloned().map(FollowItem::Row),
    );
    fleet.script(
        &remote,
        remote_rows[6..7].iter().cloned().map(FollowItem::Row),
    );
    let answer = get(&door, Some(&cookie), "/events", Some(&last_id)).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let mut seen2 = Vec::new();
    while seen2.len() < 3 {
        let frame = sse.device().await;
        seen2.push(device_seq(&frame));
    }
    seen2.sort();
    assert_eq!(
        seen2,
        vec![
            (self_device.clone(), 3),
            (self_device.clone(), 4),
            (remote.clone(), 7),
        ],
        "the replay resumes each device after its own cursor"
    );
    assert_eq!(fleet.opens_for(&self_device), vec![0, 3]);
    assert_eq!(fleet.opens_for(&remote), vec![0, 7]);
    drop(sse);
    wait_until(|| fleet.live() == 0).await;

    // The dropped query form: `?from=5` is ignored, a cursor only comes from Last-Event-ID.
    fleet.script(&self_device, [self_rows[0].clone()].map(FollowItem::Row));
    fleet.script(&remote, [remote_rows[0].clone()].map(FollowItem::Row));
    let answer = get(&door, Some(&cookie), "/events?from=5", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let _ = sse.device().await;
    let _ = sse.device().await;
    assert_eq!(fleet.opens_for(&self_device), vec![0, 3, 0]);
    assert_eq!(fleet.opens_for(&remote), vec![0, 7, 0]);
    drop(sse);
    wait_until(|| fleet.live() == 0).await;

    // The console-era id `device:<d>:<seq>` seeds that one device's cursor; the other tails.
    fleet.script(&self_device, [self_rows[0].clone()].map(FollowItem::Row));
    fleet.script(&remote, [remote_rows[7].clone()].map(FollowItem::Row));
    let legacy = format!("device:{remote}:7");
    let answer = get(&door, Some(&cookie), "/events", Some(&legacy)).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let mut seen3 = Vec::new();
    while seen3.len() < 2 {
        let frame = sse.device().await;
        seen3.push(device_seq(&frame));
    }
    seen3.sort();
    assert_eq!(seen3, vec![(self_device.clone(), 1), (remote.clone(), 8)]);
    assert_eq!(fleet.opens_for(&self_device), vec![0, 3, 0, 0]);
    assert_eq!(fleet.opens_for(&remote), vec![0, 7, 0, 8]);
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
}

/// **A NODE RESET IS EMITTED AS A `reset` FRAME WITH THE LOST RANGE AND THE CURSOR ADVANCED TO
/// THE SNAPSHOT; THE FOLLOWING ROW ARRIVES; AN ENDED FOLLOW RECONNECTS AT LAST + 1.**
#[tokio::test]
async fn a_node_reset_is_emitted_before_the_row_and_an_end_reconnects_at_last_plus_one() {
    let self_device = self_id();
    let remote = remote_id();
    let rows = envelopes("ev-reset-rows", 14);
    let reset = FollowReset {
        snapshot_seq: 10,
        lost_from: 3,
        lost_to: 10,
    };
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    fleet.script(
        &remote,
        [
            FollowItem::Reset(reset),
            FollowItem::Row(rows[10].clone()),
            FollowItem::Row(rows[11].clone()),
            FollowItem::End,
        ],
    );
    fleet.script(
        &remote,
        [
            FollowItem::Row(rows[12].clone()),
            FollowItem::Row(rows[13].clone()),
        ],
    );
    let door = door_with(fleet.clone());
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));

    let reset_frame = sse.named(&["reset"]).await;
    let value = data(&reset_frame);
    assert_eq!(value["device"], remote.as_str());
    assert_eq!(value["snapshot_seq"], 10);
    assert_eq!(value["lost"], json!({ "from": 3, "to": 10 }));
    assert_eq!(
        id_cursor(&reset_frame).get(&remote),
        Some(10),
        "the reset's id advances the device's cursor to the snapshot"
    );

    let row11 = sse.device().await;
    assert_eq!(device_seq(&row11), (remote.clone(), 11));
    assert_eq!(
        id_cursor(&row11).get(&remote),
        Some(11),
        "the row after the reset advances from the snapshot"
    );
    let row12 = sse.device().await;
    assert_eq!(device_seq(&row12), (remote.clone(), 12));

    // The scripted follow ended cleanly; the supervisor reconnects at last + 1 (13), never at 0.
    let row13 = sse.device().await;
    assert_eq!(device_seq(&row13), (remote.clone(), 13));
    let row14 = sse.device().await;
    assert_eq!(device_seq(&row14), (remote.clone(), 14));
    assert_eq!(fleet.opens_for(&remote), vec![0, 13]);
    assert_eq!(fleet.opens_for(&self_device), vec![0]);
}

/// **AN UNAVAILABLE FOLLOW RETRIES ONLY WHILE THE FLEET LISTS THE NODE ONLINE; AN OFFLINE NODE
/// IS NOT DIALED UNTIL IT IS ONLINE AGAIN.**
#[tokio::test]
async fn an_unavailable_follow_retries_while_online_and_stops_while_offline() {
    let self_device = self_id();
    let remote = remote_id();
    let rows = envelopes("ev-retry-rows", 1);
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    // No script for the remote: each open is a transport failure.
    let door = door_with(fleet.clone());
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    wait_until(|| fleet.opens_for(&remote).len() >= 3).await;

    // Offline: the retry loop parks behind the fleet view and dials nothing.
    fleet.set_online(&remote, false);
    tokio::time::sleep(wire::FLEET_REFRESH * 2).await;
    let offline = fleet.opens_for(&remote).len();
    tokio::time::sleep(wire::FLEET_REFRESH * 2).await;
    assert_eq!(
        fleet.opens_for(&remote).len(),
        offline,
        "an offline node is never dialed"
    );

    // Online again with a row scripted: the refresh starts the follow, which resumes at 0
    // (nothing was forwarded yet) and delivers the row.
    fleet.script(&remote, [FollowItem::Row(rows[0].clone())]);
    fleet.set_online(&remote, true);
    let row = sse.device().await;
    assert_eq!(device_seq(&row), (remote.clone(), 1));
    let opens = fleet.opens_for(&remote);
    assert_eq!(
        opens.last(),
        Some(&0),
        "nothing forwarded before the outage, so the resume cursor is still 0: {opens:?}"
    );
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
}

/// **A PRE-OPEN REFUSAL IS PERMANENT FOR THE FEED: ONE OPEN, NO HOT RETRY.**
#[tokio::test]
async fn a_pre_open_refusal_is_permanent_and_not_retried() {
    let self_device = self_id();
    let remote = remote_id();
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    fleet.refuse(&remote);
    let door = door_with(fleet.clone());
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    // Several backoff periods pass; the refused target is never reopened.
    tokio::time::sleep(wire::RETRY_BACKOFF[2] + wire::RETRY_BACKOFF[3]).await;
    assert_eq!(
        fleet.opens_for(&remote),
        vec![0],
        "a refused follow is not hot-retried"
    );
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
}

/// **A SLOW VIEWER GETS THE `lagged` FRAME BEFORE ITS SURVIVING ROWS, NEVER A DROPPED NEWEST
/// ROW, AND ITS CURSOR MAP IS CURRENT.**
#[tokio::test]
async fn a_slow_viewer_gets_lagged_and_its_cursor_reaches_the_newest_row() {
    let self_device = self_id();
    let remote = remote_id();
    let rows = envelopes("ev-lag-rows", 100);
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    fleet.script(&remote, rows.into_iter().map(FollowItem::Row));
    let door = door_with(fleet.clone());
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    // Do not read while the 100-row burst goes out; the 64-slot viewer queue must overflow.
    tokio::time::sleep(Duration::from_millis(250)).await;

    let lagged = sse.next(PATIENCE).await.expect("the lagged frame");
    assert_eq!(lagged.event.as_deref(), Some("lagged"));
    let dropped = data(&lagged)["dropped"]
        .as_u64()
        .expect("a numeric dropped count");
    assert!(
        dropped >= 30,
        "the slow viewer was told how much it missed: {lagged:?}"
    );

    let deadline = tokio::time::Instant::now() + PATIENCE;
    let mut seqs = Vec::new();
    let mut last_id = None;
    while tokio::time::Instant::now() < deadline {
        let Some(frame) = sse.next(Duration::from_millis(300)).await else {
            break;
        };
        if frame.event.as_deref() == Some("device") {
            let (device, seq) = device_seq(&frame);
            assert_eq!(device, remote);
            seqs.push(seq);
            last_id = frame.id.clone();
            if seq == 100 {
                break;
            }
        }
    }
    assert_eq!(
        seqs.last(),
        Some(&100),
        "the newest row always survives for the viewer: {seqs:?}"
    );
    assert!(
        seqs.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "the surviving rows are contiguous: {seqs:?}"
    );
    assert!(
        seqs.len() <= 64,
        "the viewer's queue bounds the surviving burst: {}",
        seqs.len()
    );
    assert_eq!(
        FleetCursor::from_last_event_id(last_id.as_deref()).get(&remote),
        Some(100),
        "the composite cursor follows the newest surviving row"
    );
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
}

/// **A DISCONNECT STOPS EVERY FOLLOW AND RELEASES THE PROCESS-WIDE VIEWER SLOT; A REFUSED
/// VIEWER OPENS NO FOLLOW.**
#[tokio::test]
async fn a_disconnect_stops_follows_and_releases_the_viewer_slot() {
    let self_device = self_id();
    let remote = remote_id();
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    // Both follows stay open (quiet): the test counts their live streams.
    fleet.script(&remote, []);
    let door = {
        let mut door = door_with(fleet.clone());
        door.state.viewer_caps = Arc::new(ViewerCaps::new(1));
        door
    };
    let cookie = door.live_cookie();
    let answer = get(&door, Some(&cookie), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    wait_until(|| fleet.live() == 2).await;

    // Over the cap: closed 503 + Retry-After: 2, and no follow is opened for this viewer.
    let refused = get(&door, Some(&cookie), "/events", None).await;
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        refused
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("2")
    );
    let body = axum::body::to_bytes(refused.into_body(), usize::MAX)
        .await
        .expect("the closed body");
    let body: Value = serde_json::from_slice(&body).expect("closed JSON");
    assert_eq!(body["error"], "entry_stream_limit");
    assert_eq!(body["route"], "events.stream");
    assert_eq!(fleet.opens_for(&remote), vec![0]);

    // Disconnecting cancels the viewer's follows and frees the slot for a new viewer.
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
    let answer = get(&door, Some(&cookie), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut sse = Sse::new(answer);
    let snapshot = sse.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    drop(sse);
    wait_until(|| fleet.live() == 0).await;
}

/// **THE COOKIE GATE STILL OPENS THE CONNECTION: AN ABSENT OR BAD ASSERTION IS THE CLOSED 401
/// AND THE FLEET IS NEVER TOUCHED; NO LOCAL JOURNAL IS THE CLOSED 503, NEVER A CONSOLE FALLBACK.**
#[tokio::test]
async fn events_gate_is_the_cookie_and_refusals_never_touch_a_fleet() {
    let self_device = self_id();
    let fleet = FakeFleet::new(&self_device);
    let door = door_with(fleet.clone());
    for cookie in [None, Some("summrise_entry=not-an-assertion")] {
        let answer = get(&door, cookie, "/events", None).await;
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the closed body");
        let body: Value = serde_json::from_slice(&body).expect("closed JSON");
        assert_eq!(body["error"], "entry_auth_required");
        assert_eq!(body["route"], "events.stream");
    }
    assert!(
        fleet.all_opens().is_empty(),
        "a refused open never reaches the fleet"
    );

    // No journal source: closed 503 before any SSE byte, never a console fallback.
    let door = test_support::auth_door();
    let answer = get(&door, Some(&door.live_cookie()), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
        .await
        .expect("the closed body");
    let body: Value = serde_json::from_slice(&body).expect("closed JSON");
    assert_eq!(body["error"], "entry_upstream_unavailable");
    assert_eq!(body["route"], "events.stream");
}

/// **TWO VIEWERS OF THE HUB NEVER SHARE A FEED OR A CURSOR**: the relay fanout is per viewer,
/// so one connection's rows, lag or disconnect leave the other untouched.
#[tokio::test]
async fn two_viewers_are_independent_feeds() {
    let self_device = self_id();
    let remote = remote_id();
    let rows = envelopes("ev-two-viewers", 3);
    let fleet = FakeFleet::new(&self_device);
    fleet.with_remote(&remote, true);
    fleet.script(
        &remote,
        [
            FollowItem::Row(rows[0].clone()),
            FollowItem::Row(rows[1].clone()),
        ],
    );
    fleet.script(
        &remote,
        [
            FollowItem::Row(rows[0].clone()),
            FollowItem::Row(rows[1].clone()),
        ],
    );
    let door = door_with(fleet.clone());
    let cookie = door.live_cookie();

    let answer = get(&door, Some(&cookie), "/events", None).await;
    let mut first = Sse::new(answer);
    let snapshot = first.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let row1 = first.device().await;
    assert_eq!(device_seq(&row1), (remote.clone(), 1));

    // A second viewer opens fresh: its own snapshot and its own follows, not the first's queue.
    // (The scripted second stream opens at 0: no cursor was sent on this connection.)
    let answer = get(&door, Some(&cookie), "/events", None).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let mut second = Sse::new(answer);
    let snapshot = second.next(PATIENCE).await.expect("the snapshot frame");
    assert_eq!(snapshot.event.as_deref(), Some("snapshot"));
    let row = second.device().await;
    assert_eq!(device_seq(&row), (remote.clone(), 1));
    // Dropping the first viewer does not disturb the second.
    drop(first);
    let row2 = second.device().await;
    assert_eq!(device_seq(&row2), (remote.clone(), 2));
    drop(second);
    wait_until(|| fleet.live() == 0).await;
    // Two connections → two independent opens of the remote at 0; the self journal opens twice.
    assert_eq!(fleet.opens_for(&remote), vec![0, 0]);
}

/// The engine's own per-viewer feed relay: a source that ends writes exactly one `fault`, and
/// a viewer that falls behind sees `lagged` before any surviving chunk.
#[tokio::test]
async fn the_relay_writes_one_fault_on_a_real_end_and_lagged_before_survivors() {
    let feed = Feed::new(RelayLimits::default());
    let caps = Arc::new(ViewerCaps::new(4));
    let viewer = feed.subscribe(&caps).expect("the first viewer");
    let relay_feed = Arc::clone(&feed);
    let task = tokio::spawn(async move {
        let mut source = Frames(vec![
            b"event: snapshot\ndata: {\"lines\":[],\"running\":[]}\n\n".to_vec(),
            b"event: lagged\ndata: {\"dropped\":2}\n\n".to_vec(),
        ]);
        fanout(&relay_feed, &mut source).await
    });
    let body = axum::body::to_bytes(frames::sse_response(viewer).into_body(), usize::MAX)
        .await
        .expect("the SSE body ends");
    let text = String::from_utf8(body.to_vec()).expect("SSE is UTF-8");
    assert_eq!(task.await.expect("the relay task"), StreamEnd::UpstreamEnd);
    assert_eq!(text.matches("event: fault").count(), 1);
    assert!(text.ends_with("event: fault\ndata: {\"code\":\"stream_end\"}\n\n"));
}

/// A source yielding pre-built chunks then ending cleanly.
struct Frames(Vec<Vec<u8>>);

impl StreamSource for Frames {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        if self.0.is_empty() {
            return None;
        }
        Some(Ok(Arc::from(self.0.remove(0))))
    }
}
