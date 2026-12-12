//! the fleet day view and registry persistence.

use crate::common::{
    authenticate_on, get, post_json, public_hex, register_fixture_device,
    registration_body_signed_by, seed_audit_file, send, signing_key, Fixture, DAY_MS, MINUTE_MS,
    START_MS,
};
use axum::http::StatusCode;
use serde_json::json;
use serde_json::Value;
use std::fs;

/// **THE FLEET COMPARES THE WORK, NOT ONLY THE PRESENCE.** Each row carries the AI's calls in the
/// local calendar day, by the same rule the hub's day line and Activity's header use:
/// `caller: "client"`, or no caller with a token; never the console's own read, a failed poll, a
/// channel boundary, or an unattributed line. The counts come from the day read `/audit/day`
/// serves, so a route the page polls cannot pay two rules for one day.
#[tokio::test]
async fn the_fleet_states_each_machines_day_from_the_days_read() {
    let fixture = Fixture::new("fleet-day");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    let gamma = register_fixture_device(&fixture, &signing_key(0xc3)).await;
    let delta = register_fixture_device(&fixture, &signing_key(0xd4)).await;
    let token = "ab".repeat(32);

    // The file's first line is exactly local midnight: the day is whole, not a `since` read.
    let midnight = json!({
        "ts_ms": local_midnight(START_MS), "kind": "mcp", "device_id": gamma,
        "status": 200, "tool": "terminal.list", "caller": "console",
    });

    // One line of each kind the rule has to tell apart. Alpha gets the mixed window; beta's two
    // calls are a plain client's; gamma has only the console's read; delta has no line at all.
    let lines = vec![
        midnight,
        json!({
            "ts_ms": 900, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
        json!({
            "ts_ms": 800, "kind": "mcp", "device_id": alpha, "status": 424,
            "tool": "runs.exec", "caller": "client",
        }),
        // No caller + a token is a client call from before the field, and this one failed inside
        // an HTTP 200 (the device's own JSON-RPC error).
        json!({
            "ts_ms": 700, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.write", "token_id": token, "detail": "jsonrpc error -32002",
        }),
        // The console's own read, unattributed line, failed poll and boundary are not work.
        json!({
            "ts_ms": 600, "kind": "mcp", "device_id": alpha, "status": 500,
            "tool": "terminal.list", "caller": "console",
        }),
        json!({
            "ts_ms": 550, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.list",
        }),
        json!({
            "ts_ms": 500, "kind": "poll", "device_id": alpha, "status": 502,
            "detail": "device offline",
        }),
        json!({
            "ts_ms": 450, "kind": "device", "device_id": alpha, "status": 200,
            "tool": "device.left", "caller": "console",
        }),
        json!({
            "ts_ms": 400, "kind": "mcp", "device_id": beta, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
        json!({
            "ts_ms": 350, "kind": "mcp", "device_id": beta, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let rows = fleet.as_array().expect("a list");
    assert_eq!(rows.len(), 4, "one row per registered machine: {fleet}");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(id))
            .unwrap_or_else(|| panic!("{id} is a row: {fleet}"))
    };

    assert_eq!(
        row(&alpha)["today"],
        json!({ "client_calls": 3, "failed": 2 }),
        "two `client` calls and the proven token call, two of them failed: {fleet}"
    );
    assert_eq!(
        row(&beta)["today"],
        json!({ "client_calls": 2, "failed": 0 }),
        "the failed half is a count, not a sentence, at the route: {fleet}"
    );
    assert_eq!(
        row(&gamma)["today"],
        json!({ "client_calls": 0, "failed": 0 }),
        "a machine the window holds only console reads for has a day of zero calls: {fleet}"
    );
    assert!(
        row(&delta).get("today").is_none(),
        "a machine with no line in the window serves no day rather than a zero: {fleet}"
    );
    for id in [&alpha, &beta, &gamma] {
        assert!(
            row(id)["today"]["client_calls"].is_u64() && row(id)["today"]["failed"].is_u64(),
            "a present day always carries both numbers: {fleet}"
        );
    }

    // The hub's day is the same read under the same rule: `/audit/day` is what the page's header
    // counts, and the fleet's `today` is one row of it.
    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        day["client_calls"],
        row(&alpha)["today"]["client_calls"],
        "the row's calls and the day route are one read: {day}"
    );
    assert_eq!(day["failed"], row(&alpha)["today"]["failed"]);
}

/// The local midnight this test's fixture clock cuts at, computed the way the console computes it:
/// the page and the console share the operator's timezone, so a test that runs in UTC and one that
/// runs in +08 both put the fixtures on the same side of the cut.
fn local_midnight(now_ms: u64) -> u64 {
    use chrono::{Local, TimeZone};
    let now = Local
        .timestamp_millis_opt(now_ms as i64)
        .single()
        .expect("the fixture clock is a local instant");
    let midnight = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("a date has a midnight");
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .expect("the local day has a first instant")
        .timestamp_millis()
        .max(0) as u64
}

/// **TODAY IS THE DAY, NOT THE WINDOW IN HAND.** The measured defect: at 21:23 DESKTOP-14RJCR8's
/// fleet row said `554 calls · 53 failed`, and half an hour later `529 calls · 53 failed`; the
/// newest 2,000-line window slid forward and took the day's earlier calls with it. The day read
/// starts at local midnight, so the window may hold only three of the day's ten calls while the row
/// still says ten.
#[tokio::test]
async fn the_fleet_serves_the_whole_day_not_the_newest_window() {
    let fixture = Fixture::new("fleet-day-not-window");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    let now = fixture.now_ms();

    // Alpha's ten calls are the day's first; beta's 1,997 newer calls push seven of them out of the
    // fleet's 2,000-line window. The window holds three; the day holds ten.
    // The file's first line is exactly local midnight: the day is whole, so no `since` is served.
    let mut lines: Vec<Value> = vec![json!({
        "ts_ms": local_midnight(now),
        "kind": "device",
        "device_id": beta.as_str(),
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    })];
    lines.extend((0..10).map(|index| {
        json!({
        "ts_ms": now - 40_000 + index * 1_000,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        })
    }));
    for index in 0..1_997 {
        lines.push(json!({
            "ts_ms": now - 20_000 + index * 10,
            "kind": "mcp",
            "device_id": beta.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }));
    }
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let row = fleet
        .as_array()
        .expect("a list")
        .iter()
        .find(|row| row["id"] == json!(alpha))
        .expect("alpha's row");
    assert_eq!(
        row["today"],
        json!({ "client_calls": 10, "failed": 0 }),
        "the day is ten; the window held three: {fleet}"
    );

    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(
        day,
        json!({
            "day_start_ms": local_midnight(fixture.now_ms()),
            "client_calls": 10,
            "failed": 0,
            "console": 0,
            "console_failed": 0,
            "poll": 0,
            "poll_failed": 0,
            "unattributed": 0,
            "unattributed_failed": 0,
            // The scan read the whole day: a boundary and the two machines' calls.
            "lines_read": 2_008,
        }),
        "the day route and the fleet's today are one read: {day}"
    );
}

/// A file that starts after midnight is a partial day, and says where its coverage starts: the
/// rotation's oldest line, not a whole day the read cannot prove.
#[tokio::test]
async fn a_file_that_starts_after_midnight_says_since() {
    let fixture = Fixture::new("fleet-day-since");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    // Ten minutes after local midnight, the shape a rotation leaves behind.
    let since = local_midnight(now) + 10 * MINUTE_MS;
    let lines = vec![
        json!({
            "ts_ms": since,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
        json!({
            "ts_ms": since + MINUTE_MS,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 500,
            "tool": "files.read",
            "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let row = fleet
        .as_array()
        .expect("a list")
        .iter()
        .find(|row| row["id"] == json!(alpha))
        .expect("alpha's row");
    assert_eq!(
        row["today"],
        json!({ "client_calls": 2, "failed": 1, "since_ms": since }),
        "the row states the time its coverage starts: {fleet}"
    );

    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(day["since_ms"], json!(since));
    assert_eq!(day["client_calls"], json!(2));
    assert_eq!(day["failed"], json!(1));
}

/// A machine whose only line is yesterday's has no day today, even though the newest window still
/// holds the yesterday line. A zero would be a fact about a window, not about today.
#[tokio::test]
async fn a_machine_with_no_line_today_serves_no_day() {
    let fixture = Fixture::new("fleet-day-yesterday");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    fixture.advance_ms(DAY_MS);
    let now = fixture.now_ms();
    let lines = vec![
        // Alpha worked yesterday, inside the newest window.
        json!({
            "ts_ms": now - DAY_MS + MINUTE_MS,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
        // Beta worked today.
        json!({
            "ts_ms": now - MINUTE_MS,
            "kind": "mcp",
            "device_id": beta.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let rows = fleet.as_array().expect("a list");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(id))
            .unwrap_or_else(|| panic!("{id} is a row: {fleet}"))
    };
    assert!(
        row(&alpha).get("today").is_none(),
        "yesterday is not today: a day may not be borrowed from the window: {fleet}"
    );
    assert_eq!(
        row(&beta)["today"],
        json!({ "client_calls": 1, "failed": 0 })
    );
}

/// **THE DAY'S ANSWER IS CHECKABLE FROM THE WINDOW IT SITS ABOVE (the forty-fourth list, item 2).**
///
/// The item that opened this work claimed the day "read 302 lines to answer a day the window shows
/// holding 1,000+" and that the read was partial while saying it was whole. The measurement that
/// disproved it is arithmetic anyone can repeat: take the window, keep the lines at or after the
/// answer's own `day_start_ms`, count them by the server's own client rule, and compare with
/// `lines_read` and `client_calls`. 689 of the 1,000 were BEFORE the cut; the 311 at or after it are
/// the day, and 312 = 311 + the one line that proved the cut.
///
/// This test seeds that shape and refuses a day whose scan is not the rows at or after its cut.
#[tokio::test]
async fn the_day_scan_covers_exactly_the_rows_at_or_after_its_cut() {
    let fixture = Fixture::new("day-scan-coverage");
    // **A CLOCK WITH A DAY IN IT, SET BEFORE THE SESSION IS MINTED.** The fixture starts at
    // 1,000,000 ms (1970), whose local midnight is the epoch — a clock with no day to read. Advancing
    // after `authenticate` would expire the cookie the session was minted with (measured: a 401).
    fixture.advance_ms(1_700_000_000_000);
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    let midnight = local_midnight(now);
    // A fixture whose local midnight is the epoch has no day to test; say so rather than assert
    // against a clock that cannot have one.
    assert!(midnight > 0, "the fixture's clock has no local day: {now}");
    let mut lines = Vec::new();
    // Three rows from the day before: they are NOT the day, and the scan must not count them.
    // `saturating_sub` because a fixture whose clock is minutes after epoch has no day before it,
    // and a test that panics on arithmetic proves nothing about the read.
    for offset in [86_400_000u64, 90_000_000, 120_000_000] {
        let Some(before) = midnight.checked_sub(offset) else {
            continue;
        };
        lines.push(json!({
            "ts_ms": before,
            "kind": "mcp",
            "device_id": alpha,
            "status": 200,
            "tool": "files.read",
            "caller": "client"
        }));
    }
    // Five rows inside the day: two client calls, two console reads, one boundary.
    lines.push(json!({ "ts_ms": midnight + 1_000, "kind": "device", "device_id": alpha, "status": 200, "tool": "device.joined", "caller": "console" }));
    lines.push(json!({ "ts_ms": midnight + 60_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.read", "caller": "client" }));
    lines.push(json!({ "ts_ms": midnight + 120_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "runs.exec", "caller": "client" }));
    lines.push(json!({ "ts_ms": midnight + 180_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "state.get", "caller": "console" }));
    lines.push(json!({ "ts_ms": midnight + 240_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "plugins.list", "caller": "console" }));
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, day) = send(fixture.app(), get("/audit/day", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");

    // THE ANSWER'S OWN CUT decides which rows are the day; anything else is a second convention.
    let cut = day["day_start_ms"]
        .as_u64()
        .expect("the answer names its cut");
    let inside: Vec<_> = lines
        .iter()
        .filter(|line| line["ts_ms"].as_u64().unwrap_or(0) >= cut)
        .collect();
    assert_eq!(
        day["client_calls"],
        json!(2),
        "two client calls inside the day: {day}"
    );
    // **THE BOUNDARY IS A FACT ABOUT THE MACHINE, NOT WORK.** `is_channel_boundary` drops
    // `device.joined` / `device.left` from every bucket, so the join line is in none of the day's
    // numbers while still being one of the lines the scan read — the two reads are the console's 2.
    assert_eq!(
        day["console"],
        json!(2),
        "the two reads are the console's lines; the boundary is in no bucket: {day}"
    );
    // **THE SCAN TOUCHED THE WHOLE DAY, NOT A SLICE OF IT.** `lines_read` is every line examined,
    // which is the day's rows plus the one older line that proved where the day starts.
    assert_eq!(
        day["lines_read"],
        json!(inside.len() + 1),
        "the scan examined the day's {} rows and one proving line, not a slice: {day}",
        inside.len()
    );
    // And a whole day says so: `since_ms` is absent, because the scan did reach midnight.
    assert!(
        day.get("since_ms").is_none() || day["since_ms"].is_null(),
        "a whole day must not name a coverage start: {day}"
    );
}

#[tokio::test]
async fn the_day_route_counts_the_pages_four_buckets_from_midnight() {
    let fixture = Fixture::new("day-buckets");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    let token = "ab".repeat(32);
    let lines = vec![
        // The file's first line is exactly local midnight: the day is whole.
        json!({ "ts_ms": local_midnight(now), "kind": "device", "device_id": alpha, "status": 200, "tool": "device.joined", "caller": "console" }),
        json!({ "ts_ms": now - 60_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.read", "caller": "client" }),
        json!({ "ts_ms": now - 50_000, "kind": "mcp", "device_id": alpha, "status": 424, "tool": "runs.exec", "caller": "client" }),
        // A token with no caller is a client call; its JSON-RPC error is a failure inside a 200.
        json!({ "ts_ms": now - 40_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.write", "token_id": token, "detail": "jsonrpc error -32002" }),
        json!({ "ts_ms": now - 30_000, "kind": "mcp", "device_id": alpha, "status": 500, "tool": "terminal.list", "caller": "console" }),
        json!({ "ts_ms": now - 20_000, "kind": "poll", "device_id": alpha, "status": 502, "detail": "device offline" }),
        json!({ "ts_ms": now - 15_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.list" }),
        json!({ "ts_ms": now - 10_000, "kind": "device", "device_id": alpha, "status": 200, "tool": "device.left", "caller": "console" }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, day) = send(fixture.app(), get("/audit/day", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(
        day,
        json!({
            "day_start_ms": local_midnight(now),
            "client_calls": 3,
            "failed": 2,
            "console": 1,
            "console_failed": 1,
            "poll": 1,
            "poll_failed": 1,
            "unattributed": 1,
            "unattributed_failed": 0,
            // The midnight boundary is read too: it is what proves the day is whole.
            "lines_read": 8,
        }),
        "one line per bucket, and the boundary in none of them: {day}"
    );
}

#[tokio::test]
async fn an_id_that_is_not_the_public_key_is_400() {
    let fixture = Fixture::new("id-mismatch");
    let key = signing_key(0x55);
    let other = signing_key(0x56);
    let now = fixture.now_ms();

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/devices",
            registration_body_signed_by(&key, &public_hex(&other), &"00".repeat(32), now),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("id_mismatch"));

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/devices",
            json!({
                "id": "not-hex",
                "public_key": public_hex(&key),
                "code": "00".repeat(32),
                "ts_ms": now,
                "signature": "00".repeat(64),
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_public_key_that_is_not_an_ed25519_point_is_400() {
    let fixture = Fixture::new("bad-key");

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/devices",
            json!({
                "id": "zz".repeat(32),
                "public_key": "zz".repeat(32),
                "code": "00".repeat(32),
                "ts_ms": fixture.now_ms(),
                "signature": "00".repeat(64),
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("invalid_public_key"));
}

#[tokio::test]
async fn the_registry_is_persisted_atomically_and_survives_a_restart() {
    let fixture = Fixture::new("persist");
    let key = signing_key(0x66);

    let (_, _) = fixture.register(&key).await;

    let path = fixture.config.data.join("devices.json");
    assert!(
        path.is_file(),
        "the registry is written where the flag says"
    );
    assert!(
        !fixture.config.data.join("devices.json.tmp").exists(),
        "the atomic write leaves no temporary file behind"
    );

    let on_disk: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0]["public_key"], json!(public_hex(&key)));

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1);
}
