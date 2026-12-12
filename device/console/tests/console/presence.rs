//! health, channel presence, outages and the device-measured recovery gap.

use crate::common::{
    audit_lines, authenticate_on, connected_device, fleet_row, get, open_channel, post_json_bearer,
    present_device, register_fixture_device, seed_audit_file, send, send_with_headers, signing_key,
    wait_until_offline, wait_until_online, DeviceSocket, Fixture, TestServer, DAY_MS, MINUTE_MS,
    START_MS,
};
use axum::http::StatusCode;
use axum::Router;
use futures_util::SinkExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// **EVERY ANSWER CARRIES THE BROWSER MITIGATIONS.** Measured on the live console before this
/// test: `x-frame-options`, `cache-control` and `content-type` — nothing about sniffing, referrers
/// or what the page may embed. The middleware that sets them is one layer, so one test reads them.
#[tokio::test]
async fn every_answer_carries_the_browser_mitigations() {
    let fixture = Fixture::new("security-headers");

    let (status, headers, _) = send_with_headers(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'none'; object-src 'none'; base-uri 'self'")
    );
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "a cached page is yesterday's page"
    );
}

#[tokio::test]
async fn health_reports_status_device_count_and_uptime_without_auth() {
    let fixture = Fixture::new("health");

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["devices"], json!(0));
    assert_eq!(body["online"], json!(0), "nothing is connected yet: {body}");
    assert_eq!(
        body["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "the endpoint an operator checks answers which build is running"
    );
    assert!(
        body["uptime_s"].as_u64().is_some(),
        "uptime is a whole number of seconds: {body}"
    );

    register_fixture_device(&fixture, &signing_key(0x7c)).await;
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1));
    // Registered is not connected: the count that answers "is anything up" stays 0 until a channel
    // opens, which is the distinction a known-device count cannot make.
    assert_eq!(body["online"], json!(0), "{body}");
}

/// **ONLINE IS THE QUESTION.** `devices` counts the registry and stays the same whether anything is
/// connected; `online` counts the channels that are open at this instant. This opens one.
#[tokio::test]
async fn health_counts_a_connected_device_as_online() {
    let fixture = Fixture::new("health-online");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0x7b)).await;

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1), "{body}");
    assert_eq!(
        body["online"],
        json!(1),
        "the channel the test opened is counted: {body}"
    );
}

/// **THE FIELD MOVES BOTH WAYS.** The incident of 2026-10-29 was a channel that went away; the test
/// above proves an open channel counts. This one proves a channel that drops stops counting — the
/// state an operator (or a supervisor) needs to see, and the one the old `devices` count could not
/// express.
#[tokio::test]
async fn health_stops_counting_a_device_whose_channel_closed() {
    let fixture = Fixture::new("health-offline");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, device) = present_device(&fixture, &server, &signing_key(0x7a)).await;

    let (_, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(body["online"], json!(1), "the channel is open: {body}");

    drop(device);

    // The close is asynchronous: the channel task notices the socket ended.
    let mut last = body;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (_, body) = send(fixture.app(), get("/health", None)).await;
        if body["online"] == json!(0) {
            assert_eq!(
                body["devices"],
                json!(1),
                "the device is still known: {body}"
            );
            return;
        }
        last = body;
    }
    panic!("the dropped channel still counts as online: {last}");
}

/// **A SOCKET IS NOT PRESENCE.** The live finding (2026-11-05): DESKTOP-14RJCR8 was offline on the
/// tailnet for 7+ minutes (`tailscale status` said "offline, last seen 7m ago") while `/fleet`
/// served `"online": true`, because the console asked whether a channel existed instead of whether
/// the device had said anything on it. A half-open socket to a sleeping machine kept claiming it was
/// there. This is the same shape with the clock under our hand: a channel that opened and sent no
/// frame is offline, and the console omits a moment it never observed.
#[tokio::test]
async fn a_channel_that_has_sent_no_frame_is_not_online() {
    let fixture = Fixture::new("presence-no-frame");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x61)).await;
    let session = fixture.authenticate().await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");

    // The upgrade callback registers the channel asynchronously. Wait for its join boundary rather
    // than guessing with a sleep: once the line is on disk, the socket exists and only a frame is
    // missing.
    wait_until_joined(&fixture, 1).await;
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "an open socket with no frame is not presence: {listed}"
    );
    assert!(
        listed.get("last_frame_ms").is_none(),
        "the console has never seen a frame, so it has no moment to serve: {listed}"
    );

    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");

    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS),
        "the frame is the moment the console saw: {listed}"
    );
}

/// **SILENCE IS OFFLINE, AND THE MOMENT IS NOT ROUNDED AWAY.** A device that reported and then
/// stopped (the sleeping machine behind a half-open TCP connection) keeps its place in the channel
/// map. The row says offline after the presence window, keeps the exact moment it was last heard,
/// and does not explain silence as a reconnect: `last_attempt` describes a real reconnect and this
/// channel never had one.
#[tokio::test]
async fn a_silent_channel_is_offline_and_keeps_the_moment_it_was_last_heard() {
    let fixture = Fixture::new("presence-silent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0x62)).await;
    let session = fixture.authenticate().await;

    let heard = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(heard["online"], json!(true), "{heard}");
    let heard_at = heard["last_frame_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a frame was seen, so the moment is served: {heard}"));

    // Seven minutes is the measured live silence; this test uses 200 s because it is past the
    // window and on the injected clock, so the numbers are deterministic.
    fixture.advance_ms(200_000);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "a channel silent past the window is offline: {listed}"
    );
    assert_eq!(
        listed["last_frame_ms"],
        json!(heard_at),
        "the moment is unchanged, not moved to now: {listed}"
    );
    assert!(
        listed.get("last_attempt").is_none(),
        "silence is not a reconnect, so the attempt line has nothing to say: {listed}"
    );
    assert!(
        listed.get("last_outage").is_none(),
        "a silent channel has not closed, so there is no outage: {listed}"
    );

    let (_, health) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(health["online"], json!(0), "{health}");

    // A frame on the SAME socket brings it back without a reconnect.
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS + 200_000),
        "the new frame moves the moment forward: {listed}"
    );
}

/// **A REOPENED CHANNEL HAS AN EMPTY PRESENCE CLOCK.** The old socket's frames are not evidence for
/// the new one: a device can open a channel and go silent before its first report. The console still
/// remembers when it last heard the device, because that moment happened and is not a claim about
/// the new socket; `online` alone is decided by frames on the channel that is live now.
#[tokio::test]
async fn a_reopened_channel_is_offline_until_it_sends_a_frame() {
    let fixture = Fixture::new("presence-reopened");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x63)).await;
    let session = fixture.authenticate().await;
    let heard = fleet_row(fixture.app(), &session, &device_id).await;
    let heard_at = heard["last_frame_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a frame was seen, so the moment is served: {heard}"));

    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;

    let mut again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");
    wait_until_joined(&fixture, 2).await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "the replacement socket has proved nothing yet: {listed}"
    );
    assert_eq!(
        listed["last_frame_ms"],
        json!(heard_at),
        "the last frame the console saw is a fact about the past, not about the new socket: {listed}"
    );

    fixture.advance_ms(1_000);
    again
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS + 1_000),
        "a frame on the new channel is what makes it online: {listed}"
    );
}

/// **THE FRAME'S UPDATE SECTION IS THE DEVICE'S OWN ACCOUNT.** The fleet row already says whether a
/// machine is online; this is what the machine says about its last start and the updater's last
/// answer. The console carries the section unchanged, per device, and the newest frame is the one
/// served — a machine that came back on the new build must not keep the refusal from before.
#[tokio::test]
async fn a_host_frame_carries_the_devices_own_update_story_to_the_fleet() {
    let fixture = Fixture::new("fleet-update-story");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x71)).await;
    let session = fixture.authenticate().await;

    let refused = json!({
        "current": "0.3.275",
        "verdict": { "outcome": "ok", "detail": "started 0.3.275" },
        "last_update": { "to": "0.3.276", "outcome": "refused", "at_ms": START_MS },
    });
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" }, "update": refused }).to_string(),
        ))
        .await
        .expect("the host frame with its update section is sent");

    let listed = wait_until_update(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["update"], refused,
        "the device's own section is carried unchanged: {listed}"
    );

    let applied = json!({
        "current": "0.3.276",
        "verdict": { "outcome": "ok", "detail": "started 0.3.276" },
        "last_update": { "to": "0.3.276", "outcome": "applied", "at_ms": START_MS + 60_000 },
    });
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" }, "update": applied }).to_string(),
        ))
        .await
        .expect("the newer host frame is sent");

    let listed = wait_until_update_value(fixture.app(), &session, &device_id, &applied).await;
    assert_eq!(
        listed["update"], applied,
        "the newest frame's story is the one served: {listed}"
    );
}

/// A device that has sent no update section (an older build) leaves the row without one. The output
/// must not invent `current: null` or a verdict, and the page draws nothing new for it.
#[tokio::test]
async fn a_frame_without_an_update_section_leaves_the_fleet_row_without_one() {
    let fixture = Fixture::new("fleet-update-absent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0x72)).await;
    let session = fixture.authenticate().await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("update").is_none(),
        "a device that sent nothing gets no section: {listed}"
    );
}

/// Wait until a frame carrying an update section has been recorded for this device.
async fn wait_until_update(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed.get("update").is_some() {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the device's update section never reached the fleet");
}

/// Wait until the row serves exactly this update section (the newest frame wins).
async fn wait_until_update_value(
    app: Router,
    session: &str,
    device_id: &str,
    expected: &Value,
) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed["update"] == *expected {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the fleet never served the newer update section");
}

/// Wait until `joins` `device.joined` boundary lines are on disk.
///
/// The upgrade callback registers a socket in a spawned task, so a test that needs "the socket
/// exists but no frame has arrived" must wait for an observable boundary rather than a sleep. The
/// line is written by `open`, before the socket is served.
async fn wait_until_joined(fixture: &Fixture, joins: usize) {
    for _ in 0..100 {
        let seen = audit_lines(fixture)
            .iter()
            .filter(|line| line["tool"] == json!("device.joined"))
            .count();
        if seen >= joins {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the channel never wrote its device.joined line");
}

/// Wait until the reconnect's `device.joined` line is on disk and the row reads it back.
async fn wait_until_outage(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed.get("last_outage").is_some() {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the reconnect never left an outage");
}

/// **THE OUTAGE THAT IS OVER IS STILL A FACT.** A fleet row says `online` again the moment a device
/// comes back; the pair of moments the console observed is what lets a menu line say "back 2h ago
/// after 41m" without opening the machine. The names are the duration and the return, because those
/// are the two a reader compares.
///
/// The two moments are audit lines now (`device.left`, `device.joined`), and the duration is their
/// difference on the console's clock. The test moves that clock between the close and the reopen so
/// the numbers are deterministic rather than a measured wall-clock race.
#[tokio::test]
async fn a_reconnect_records_how_long_the_device_was_away() {
    let fixture = Fixture::new("outage-record");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x78)).await;
    let session = fixture.authenticate().await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_outage").is_none(),
        "a device that has never gone away omits the key, rather than inventing a zero: {listed}"
    );

    let gone_at = fixture.now_ms();
    drop(device);
    // The outage starts when the console notices the close, not when the socket was dropped: wait
    // for the offline row, then measure the gap it stayed away.
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms(80);
    let back_at = fixture.now_ms();

    let _again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");

    let listed = wait_until_outage(fixture.app(), &session, &device_id).await;
    let outage = listed
        .get("last_outage")
        .unwrap_or_else(|| panic!("the reconnect leaves an outage: {listed}"));
    assert_eq!(outage["away_ms"], json!(80), "{listed}");
    assert_eq!(outage["back_at_ms"], json!(back_at), "{listed}");
    assert_eq!(
        outage["back_at_ms"].as_u64().unwrap_or(0) - outage["away_ms"].as_u64().unwrap_or(0),
        gone_at,
        "the absence began when the console saw the close: {listed}"
    );

    // The two moments are audit lines, marked as the console's own facts rather than a tool call.
    // The initial connect, the close and the reopen are the three: the outage is the last two.
    let boundaries: Vec<Value> = audit_lines(&fixture)
        .into_iter()
        .filter(|line| line["kind"] == json!("device"))
        .collect();
    assert_eq!(boundaries.len(), 3, "{boundaries:?}");
    for line in &boundaries {
        assert_eq!(line["device_id"], json!(device_id));
        assert_eq!(line["caller"], json!("console"));
        assert_eq!(line["status"], json!(200));
        assert!(
            line.get("token_id").is_none(),
            "a channel boundary is not a client call: {line}"
        );
    }
    assert_eq!(boundaries[0]["tool"], json!("device.joined"));
    assert_eq!(boundaries[0]["ts_ms"], json!(START_MS));
    assert_eq!(boundaries[1]["tool"], json!("device.left"));
    assert_eq!(boundaries[1]["ts_ms"], json!(gone_at));
    assert_eq!(boundaries[2]["tool"], json!("device.joined"));
    assert_eq!(boundaries[2]["ts_ms"], json!(back_at));
}

/// **THE ABSENCE OUTLIVES THE CONSOLE THAT WATCHED IT.** The record is the audit, not a map in the
/// process: a console restarted mid-outage still reads the close the dead process wrote and the
/// open the new one wrote, and the pair is the interval between them.
#[tokio::test]
async fn an_absence_outlives_a_console_restart() {
    let fixture = Fixture::new("outage-audit-restart");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x79)).await;
    let session = fixture.authenticate().await;

    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms(41 * MINUTE_MS);
    let _again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");

    let listed = wait_until_outage(fixture.app(), &session, &device_id).await;
    let outage = listed["last_outage"].clone();
    assert_eq!(outage["away_ms"], json!(41 * MINUTE_MS), "{listed}");

    let on_disk = fs::read_to_string(fixture.config.data.join("devices.json"))
        .expect("the device registry is readable");
    assert!(
        !on_disk.contains("last_outage") && !on_disk.contains("away_ms"),
        "the outage is not written to the device registry: {on_disk}"
    );
    let audit = serde_json::to_string(&audit_lines(&fixture)).expect("the audit serializes");
    assert!(
        audit.contains("\"tool\":\"device.left\"") && audit.contains("\"tool\":\"device.joined\""),
        "the two boundaries are audit lines: {audit}"
    );

    // A new process: the channel map is empty, the audit is not.
    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let listed = fleet_row(restarted.router(), &session, &device_id).await;
    assert_eq!(
        listed.get("last_outage"),
        Some(&outage),
        "the pair is read back from the audit, not from the dead process: {listed}"
    );
}

/// **THE AUDIT ALONE PROVES AN ABSENCE.** Seeded lines, no channel ever opened in this console: a
/// `device.left` with no return yet is not an absence; adding the `device.joined` makes it one.
#[tokio::test]
async fn a_channel_pair_in_the_audit_is_the_last_outage() {
    let fixture = Fixture::new("outage-audit-pair");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7a)).await;
    let session = fixture.authenticate().await;
    let left_at = START_MS + 1_000;
    let joined_at = START_MS + 171 * MINUTE_MS;
    let left = json!({
        "ts_ms": left_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.left",
        "caller": "console",
    });

    seed_audit_file(&fixture, "audit.jsonl", std::slice::from_ref(&left));
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_outage").is_none(),
        "a drop with no return is still away, so it is not a completed absence: {listed}"
    );

    let joined = json!({
        "ts_ms": joined_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    });
    seed_audit_file(&fixture, "audit.jsonl", &[left, joined]);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed.get("last_outage"),
        Some(&json!({
            "away_ms": joined_at - left_at,
            "back_at_ms": joined_at,
            "source": "console",
        })),
        "the pair is the absence: {listed}"
    );
}

/// **THE SILENCE'S START IS THE CLOSE THE OLD PROCESS WROTE.** The measured DESKTOP-14RJCR8 case:
/// the console restarted, so it has no `last_frame_ms`; the registry's `last_seen_ms` is the previous
/// channel's open (08:06:04) while the audit holds the close that started the silence (08:18:06).
/// `/fleet` serves that newest still-open `device.left` as `last_left_ms`, so an offline row can be
/// aged from the newest evidence the console actually has.
#[tokio::test]
async fn a_device_still_away_serves_the_close_that_started_its_silence() {
    let fixture = Fixture::new("fleet-last-left");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7b)).await;
    let session = fixture.authenticate().await;
    let left_at = START_MS + 1_000;
    let left = |ts_ms: u64| {
        json!({
            "ts_ms": ts_ms,
            "kind": "device",
            "device_id": device_id,
            "status": 200,
            "tool": "device.left",
            "caller": "console",
        })
    };

    // No boundary at all: the device has never dropped in this window, so nothing is invented.
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_left_ms").is_none(),
        "a device that has not dropped has no silence start: {listed}"
    );

    seed_audit_file(
        &fixture,
        "audit.jsonl",
        std::slice::from_ref(&left(left_at)),
    );
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_left_ms"],
        json!(left_at),
        "the open close is the silence's start: {listed}"
    );
    assert!(
        listed.get("last_outage").is_none(),
        "a close with no return is still away, not a completed absence: {listed}"
    );

    // A close followed by a join is a completed absence: the silence is over, so the close is not
    // served as the current one — `last_outage` carries it instead.
    let joined_at = left_at + 41 * MINUTE_MS;
    let joined = json!({
        "ts_ms": joined_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    });
    seed_audit_file(&fixture, "audit.jsonl", &[left(left_at), joined.clone()]);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_left_ms").is_none(),
        "a close the join answered is not the current silence: {listed}"
    );
    assert_eq!(
        listed["last_outage"]["back_at_ms"],
        json!(joined_at),
        "{listed}"
    );

    // A second close after the return: the newest open close is the one that started this silence.
    let later_left = joined_at + 2 * MINUTE_MS;
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[left(left_at), joined, left(later_left)],
    );
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_left_ms"],
        json!(later_left),
        "the newest open close starts the current silence: {listed}"
    );
}

/// **THE CONSOLE'S ATTEMPTS SURVIVE ITS OWN RESTART IN THE AUDIT.** The measured 84T: its panel
/// carried 14 failed console attempts, but `last_attempt` lives only in the console process, so a
/// console restarted since the device last connected has forgotten it. The audit file has not: the
/// newest window's `device.joined` / `device.left` rows are the tally `/fleet` serves, with the
/// lines it read and the span they cover, so an operator can tell a healthy link from one that keeps
/// being accepted and dropped. A machine with no boundary in the window gets no count — never a zero.
#[tokio::test]
async fn the_fleet_counts_each_devices_channel_joins_and_leaves_in_its_window() {
    let fixture = Fixture::new("fleet-channel-activity");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7e)).await;
    let quiet_id = register_fixture_device(&fixture, &signing_key(0x7f)).await;
    let session = fixture.authenticate().await;
    let other = "ef".repeat(32);
    let boundary = |device: &str, tool: &str, ts_ms: u64| {
        json!({
            "ts_ms": ts_ms,
            "kind": "device",
            "device_id": device,
            "status": 200,
            "tool": tool,
            "caller": "console",
        })
    };

    // 24 joins and 2 leaves for the machine, interleaved with another machine's joins and a call,
    // oldest first as the writer appends them.
    let mut lines = Vec::new();
    for index in 0..24u64 {
        lines.push(boundary(&device_id, "device.joined", START_MS + index * 3));
        if index < 2 {
            lines.push(boundary(
                &device_id,
                "device.left",
                START_MS + index * 3 + 1,
            ));
        }
        lines.push(boundary(&other, "device.joined", START_MS + index * 3 + 2));
    }
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    // The window is the 50 lines this read returned (not the 2,000-line cap), and its newest and
    // oldest lines are 71 ms apart: the sentence dates the window the counts came from.
    assert_eq!(
        listed["channel_activity"],
        json!({ "joined": 24, "left": 2, "window": 50, "span_ms": 71 }),
        "the window's joins and leaves are the console's own record: {listed}"
    );
    // A machine with no boundary in the window has no count to serve — never a zero. The other
    // machine's boundaries are its own (the unit test pins the per-device split).
    let quiet = fleet_row(fixture.app(), &session, &quiet_id).await;
    assert!(
        quiet.get("channel_activity").is_none(),
        "a machine with no boundary in the window has no count to serve: {quiet}"
    );
}

/// **AN UNDATED WINDOW KEEPS ITS COUNT AND STATES NO DURATION.** The audit's writer stamps every
/// line, but a line written before the field (or a synthetic one) cannot prove the window's ends.
/// `/fleet` omits `span_ms` rather than serving a duration the trace does not hold, and the page
/// then says the lines and no duration (task 76's second ruling).
#[tokio::test]
async fn a_channel_window_without_moments_on_its_ends_serves_no_span() {
    let fixture = Fixture::new("fleet-channel-undated");
    let device_id = register_fixture_device(&fixture, &signing_key(0x80)).await;
    let session = fixture.authenticate().await;
    let boundary = |tool: &str, ts_ms: Option<u64>| {
        let mut line = json!({
            "kind": "device",
            "device_id": device_id.as_str(),
            "status": 200,
            "tool": tool,
            "caller": "console",
        });
        if let Some(ts_ms) = ts_ms {
            line["ts_ms"] = json!(ts_ms);
        }
        line
    };
    // The oldest line carries no moment: the join and the left are counted, but the window's two
    // ends cannot be subtracted.
    let lines = vec![
        boundary("device.joined", None),
        boundary("device.left", Some(START_MS + 2)),
        boundary("device.joined", Some(START_MS + 3)),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["channel_activity"],
        json!({ "joined": 1, "left": 1, "window": 3 }),
        "the lines are counted; no span is served for an undated end: {listed}"
    );
}

// ---- C6 L2: the device-measured recovery gap ----------------------------------------------------

mod recovery_gap {
    use super::*;

    const GAP_41M_MS: u64 = 41 * MINUTE_MS;
    const GAP_2M_MS: u64 = 2 * MINUTE_MS;
    const THIRTY_DAYS_MS: u64 = 30 * DAY_MS;

    /// Replace the live channel and send the first host frame on it. The machine name is unique so a
    /// test can wait until this exact frame reached the registry before reading `/fleet`.
    async fn replace_with_frame(
        server: &TestServer,
        device_id: &str,
        token: &str,
        machine: &str,
        gap: Option<Value>,
    ) -> DeviceSocket {
        let mut socket = open_channel(server, device_id, token)
            .await
            .expect("the channel is replaced");
        let mut frame = json!({ "host": { "machine": machine, "caps": [] } });
        if let Some(gap) = gap {
            frame["channel_gap_ms"] = gap;
        }
        socket
            .send(WsMessage::Text(frame.to_string()))
            .await
            .expect("the host frame is sent");
        socket
    }

    /// `announce_host` runs after the gap has been claimed, so this host frame reaching the fleet is
    /// the point at which the row is settled — no sleep, no race with the socket task.
    async fn row_after_frame(app: Router, session: &str, device_id: &str, machine: &str) -> Value {
        for _ in 0..100 {
            let listed = fleet_row(app.clone(), session, device_id).await;
            if listed["host"]["machine"] == json!(machine) {
                return listed;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the host frame {machine} never reached the fleet");
    }

    /// The device's own measured gap is the absence when the console never wrote a close to pair:
    /// a join→join replacement leaves `outages_from` empty, and the wire field fills it.
    #[tokio::test]
    async fn a_device_gap_derives_an_absence_with_source_device() {
        let fixture = Fixture::new("recovery-gap-device");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb1)).await;
        let session = fixture.authenticate().await;
        let before = fleet_row(fixture.app(), &session, &device_id).await;
        assert!(before.get("last_outage").is_none(), "{before}");

        let back_at = fixture.now_ms();
        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-41m",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-41m").await;
        assert_eq!(
            listed.get("last_outage"),
            Some(&json!({
                "away_ms": GAP_41M_MS,
                "back_at_ms": back_at,
                "source": "device",
            })),
            "the device's own measured gap is the absence: {listed}"
        );

        // Derived, not durable: the record holds the two joins, and no gap row or field on disk.
        let boundaries: Vec<Value> = audit_lines(&fixture)
            .into_iter()
            .filter(|line| line["kind"] == json!("device"))
            .collect();
        assert_eq!(
            boundaries.len(),
            2,
            "two joins, no close and no gap row: {boundaries:?}"
        );
        for line in &boundaries {
            assert!(
                line.get("channel_gap_ms").is_none(),
                "the audit row shape is unchanged: {line}"
            );
        }
    }

    /// A frame-to-frame pair is an observed fact and outranks the device's report, even when the two
    /// disagree about how long the machine was away.
    #[tokio::test]
    async fn a_console_pair_wins_over_the_device_gap() {
        let fixture = Fixture::new("recovery-gap-precedence");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, device) =
            present_device(&fixture, &server, &signing_key(0xb2)).await;
        let session = fixture.authenticate().await;

        drop(device);
        wait_until_offline(fixture.app(), &session, &device_id).await;
        fixture.advance_ms(5 * MINUTE_MS);
        let back_at = fixture.now_ms();
        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-both",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-both").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(5 * MINUTE_MS),
            "the console's pair, not the device's 41 m: {listed}"
        );
        assert_eq!(
            listed["last_outage"]["back_at_ms"],
            json!(back_at),
            "{listed}"
        );
        assert_eq!(
            listed["last_outage"]["source"],
            json!("console"),
            "{listed}"
        );
    }

    /// Zero, negative, fractional, string, null, and stale (>30 d) gaps fabricate nothing; a real
    /// console pair in the same window still supplies the absence.
    #[tokio::test]
    async fn invalid_or_zero_gap_falls_through_to_pair_or_journal() {
        let fixture = Fixture::new("recovery-gap-invalid");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb3)).await;
        let session = fixture.authenticate().await;

        let mut sockets = Vec::new();
        for (index, gap) in [
            json!(0),
            json!(-1),
            json!(THIRTY_DAYS_MS + 1),
            json!("41m"),
            json!(Value::Null),
            json!(1.5),
        ]
        .into_iter()
        .enumerate()
        {
            let machine = format!("gap-invalid-{index}");
            sockets
                .push(replace_with_frame(&server, &device_id, &token, &machine, Some(gap)).await);
            let listed = row_after_frame(fixture.app(), &session, &device_id, &machine).await;
            assert!(
                listed.get("last_outage").is_none(),
                "an invalid gap invents no absence: {listed}"
            );
        }

        let left_at = START_MS + 1_000;
        let joined_at = left_at + 10 * MINUTE_MS;
        seed_audit_file(
            &fixture,
            "audit.jsonl",
            &[
                json!({
                    "ts_ms": left_at, "kind": "device", "device_id": device_id,
                    "status": 200, "tool": "device.left", "caller": "console",
                }),
                json!({
                    "ts_ms": joined_at, "kind": "device", "device_id": device_id,
                    "status": 200, "tool": "device.joined", "caller": "console",
                }),
            ],
        );
        let listed = fleet_row(fixture.app(), &session, &device_id).await;
        assert_eq!(
            listed["last_outage"]["source"],
            json!("console"),
            "the pair remains the fallback: {listed}"
        );
        drop(sockets);
    }

    /// A gap is a claim on one join generation: a later frame on the same socket cannot revise it.
    #[tokio::test]
    async fn a_gap_is_accepted_once_per_join_generation() {
        let fixture = Fixture::new("recovery-gap-once");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb4)).await;
        let session = fixture.authenticate().await;

        let mut socket = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-first",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-first").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(GAP_41M_MS),
            "{listed}"
        );

        socket
            .send(WsMessage::Text(
                json!({
                    "host": { "machine": "gap-second", "caps": [] },
                    "channel_gap_ms": GAP_2M_MS,
                })
                .to_string(),
            ))
            .await
            .expect("the second frame is sent");
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-second").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(GAP_41M_MS),
            "the first claim of this generation stands: {listed}"
        );
    }

    /// A claim belongs to the join that carried it; a later generation with no gap does not replay
    /// the earlier one's duration as its own absence.
    #[tokio::test]
    async fn a_stale_gap_is_not_replayed_on_a_later_frame() {
        let fixture = Fixture::new("recovery-gap-stale");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb5)).await;
        let session = fixture.authenticate().await;

        let _first = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-stale-first",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-stale-first").await;
        assert_eq!(listed["last_outage"]["source"], json!("device"), "{listed}");

        let _later = replace_with_frame(&server, &device_id, &token, "gap-stale-later", None).await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-stale-later").await;
        assert!(
            listed.get("last_outage").is_none(),
            "the new join has no gap of its own: {listed}"
        );
    }

    /// The API witness carries the source on both `/fleet` and the per-device device view, with a
    /// null absence when neither source exists — the shape L3 renders and L4 gates.
    #[tokio::test]
    async fn fleet_witness_carries_last_outage_source_device() {
        let fixture = Fixture::new("recovery-gap-witness");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb6)).await;
        let session = fixture.authenticate().await;
        let before = fleet_row(fixture.app(), &session, &device_id).await;
        assert!(before.get("last_outage").is_none(), "{before}");

        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-witness",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-witness").await;
        let outage = listed["last_outage"].clone();
        assert_eq!(
            outage.as_object().map(|entry| entry.len()),
            Some(3),
            "exactly away_ms, back_at_ms and source: {listed}"
        );
        assert_eq!(outage["source"], json!("device"), "{listed}");

        let (status, renamed) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{device_id}/name"),
                &session,
                json!({ "name": "recovery witness" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "rename: {renamed}");
        assert_eq!(renamed["last_outage"], outage, "{renamed}");
    }
}
