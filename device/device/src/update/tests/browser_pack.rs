use super::*;

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::test_support::TempDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

fn pack_zip(dir: &str, exe: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut zip = ZipWriter::new(Cursor::new(&mut out));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(format!("{dir}/{exe}"), options).unwrap();
        zip.write_all(bytes).unwrap();
        zip.finish().unwrap();
    }
    out
}

fn pin_for(zip: &[u8], exe: &[u8], dir: &str, name: &str) -> BrowserPackPin {
    BrowserPackPin {
        version: "158.0.8120.0".to_owned(),
        url: "https://example.invalid/pack.zip".to_owned(),
        zip_sha256: sha256_hex(zip),
        zip_bytes: zip.len() as u64,
        exe: name.to_owned(),
        exe_bytes: exe.len() as u64,
        exe_sha256: sha256_hex(exe),
        root: dir.to_owned(),
    }
}

/// Seed a pack that a previous, trusted install already put at `browser/current`.
fn seed_pack(install: &Path, pin: &BrowserPackPin, exe: &[u8]) {
    let current = browser_current(install);
    fs::create_dir_all(&current).unwrap();
    fs::write(current.join(&pin.exe), exe).unwrap();
}

fn staged_dirs(install: &Path) -> Vec<String> {
    let browser = install.join(BROWSER_DIR);
    if !browser.is_dir() {
        return Vec::new();
    }
    fs::read_dir(browser)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(PACK_STAGE_PREFIX) || name.starts_with(PACK_OLD_PREFIX))
        .collect()
}

fn fake_fetch(
    body: Result<Vec<u8>, String>,
) -> impl FnOnce(BrowserPackPin) -> std::future::Ready<Result<Vec<u8>, String>> {
    move |_| std::future::ready(body)
}

#[tokio::test]
async fn missing_pack_after_update_is_installed_and_verified() {
    let dir = TempDir::new("pack-missing-installed");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let exe = vec![b'A'; 4096];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();

    let state = ensure_browser_pack(&install, pin.clone(), move |pin| {
        seen.fetch_add(1, Ordering::SeqCst);
        let zip = zip.clone();
        let pin = pin.clone();
        async move {
            assert_eq!(pin.zip_bytes, zip.len() as u64);
            Ok(zip)
        }
    })
    .await;

    assert_eq!(state, BrowserPackState::Installed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        exe
    );
    assert!(browser_pack_matches(&browser_current(&install), &pin));
    assert!(staged_dirs(&install).is_empty());
}

#[tokio::test]
async fn pack_already_at_the_right_sha_is_not_downloaded_again() {
    let dir = TempDir::new("pack-present");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let exe = vec![b'B'; 1024];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &exe);

    let state = ensure_browser_pack(&install, pin, |_| async {
        panic!("a verified pack already on disk must not be downloaded again")
    })
    .await;

    assert_eq!(state, BrowserPackState::Present);
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        exe
    );
}

#[tokio::test]
async fn wrong_sha_fails_closed_and_keeps_the_old_tree() {
    let dir = TempDir::new("pack-wrong-sha");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let good_zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let mut pin = pin_for(
        &good_zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);
    pin.zip_sha256 = "0".repeat(64);

    let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(good_zip))).await;

    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("sha256"), "clear reason: {reason}");
        }
        other => panic!("a wrong digest must be refused, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());
}

#[tokio::test]
async fn wrong_size_fails_closed_and_keeps_the_old_tree() {
    let dir = TempDir::new("pack-wrong-size");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let mut pin = pin_for(
        &zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);
    pin.zip_bytes = zip.len() as u64 + 1;

    let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(zip))).await;

    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("size"), "clear reason: {reason}");
        }
        other => panic!("a wrong size must be refused, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());
}

#[tokio::test]
async fn download_failure_reports_missing_and_keeps_the_old_tree() {
    let dir = TempDir::new("pack-download-failure");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let pin = pin_for(
        &zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);

    let state = ensure_browser_pack(&install, pin, fake_fetch(Err("offline".to_owned()))).await;

    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("offline"), "honest reason: {reason}");
        }
        other => panic!("a failed download must report missing, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn disk_failure_reports_missing_and_keeps_the_old_tree() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("pack-disk-failure");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let pin = pin_for(
        &zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);

    let browser = install.join(BROWSER_DIR);
    let mode = fs::metadata(&browser).unwrap().permissions().mode();
    fs::set_permissions(&browser, fs::Permissions::from_mode(0o500)).unwrap();
    let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(zip))).await;
    fs::set_permissions(&browser, fs::Permissions::from_mode(mode)).unwrap();

    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("disk"), "honest reason: {reason}");
        }
        other => panic!("a failed write must report missing, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        old_exe
    );
}

/// The delivery audit is a first-class row in `events.jsonl`, not a line on service stderr.
fn delivery_events(data: &Path) -> Vec<serde_json::Value> {
    let path = data.join("events.jsonl");
    if !path.exists() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|row| row["event"] == "browser_pack.delivery")
        .collect()
}

/// The staging check saw a present pack; the pack was moved away before the version swap.
/// The new version's unconditional start check must install it again and record the delivery.
#[tokio::test]
async fn staging_present_but_pack_deleted_before_swap_is_installed_after_swap() {
    let dir = TempDir::new("pack-postswap-installed");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let exe = vec![b'S'; 4096];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &exe);

    // Staging: the pack is still there, so no download is needed.
    let staging = ensure_browser_pack(&install, pin.clone(), |_| async {
        panic!("staging must not download a verified pack")
    })
    .await;
    assert_eq!(staging, BrowserPackState::Present);

    // The pack is moved away between staging and the launcher's version swap.
    fs::remove_dir_all(browser_current(&install)).unwrap();
    assert!(!browser_pack_matches(&browser_current(&install), &pin));

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let after_swap = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
        let zip = zip.clone();
        move |pin| {
            seen.fetch_add(1, Ordering::SeqCst);
            let zip = zip.clone();
            let pin = pin.clone();
            async move {
                assert_eq!(pin.zip_bytes, zip.len() as u64);
                Ok(zip)
            }
        }
    })
    .await;

    assert_eq!(after_swap, BrowserPackState::Installed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(browser_pack_matches(&browser_current(&install), &pin));
    assert!(staged_dirs(&install).is_empty());
    let events = delivery_events(&data);
    assert_eq!(
        events.len(),
        1,
        "the swap re-check must be audited: {events:?}"
    );
    assert_eq!(events[0]["event"], "browser_pack.delivery");
    assert_eq!(events[0]["outcome"], "installed");
    assert_eq!(events[0]["version"], "2.0.43");
    assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
}

/// A failed download must be persisted as a Missing event with its honest reason, and must
/// leave the previous browser tree untouched.
#[tokio::test]
async fn download_failure_persists_a_missing_event_and_keeps_the_old_tree() {
    let dir = TempDir::new("pack-postswap-download-failure");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let pin = pin_for(
        &zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);

    let state = ensure_browser_pack_audited(
        &install,
        &data,
        "2.0.43",
        pin,
        fake_fetch(Err("offline".to_owned())),
    )
    .await;

    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("offline"), "honest reason: {reason}");
        }
        other => panic!("a failed download must report missing, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
        old_exe
    );
    let events = delivery_events(&data);
    assert_eq!(events.len(), 1, "the failure must be audited: {events:?}");
    assert_eq!(events[0]["outcome"], "missing");
    assert_eq!(events[0]["version"], "2.0.43");
    assert!(events[0]["reason"].as_str().unwrap().contains("offline"));
    assert!(events[0]["reason_kind"].as_str().unwrap().contains("pack"));
}

/// A sha match is idempotent: the start check records Present and never fetches the zip again.
#[tokio::test]
async fn sha_match_at_start_records_present_without_a_repeat_download() {
    let dir = TempDir::new("pack-postswap-present");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let exe = vec![b'P'; 1024];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &exe);

    let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), |_| async {
        panic!("a verified pack already on disk must not be downloaded again")
    })
    .await;

    assert_eq!(state, BrowserPackState::Present);
    assert!(browser_pack_matches(&browser_current(&install), &pin));
    let events = delivery_events(&data);
    assert_eq!(
        events.len(),
        1,
        "the start check must be audited: {events:?}"
    );
    assert_eq!(events[0]["outcome"], "present");
    assert_eq!(events[0]["version"], "2.0.43");
    assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
    assert!(events[0].get("reason").is_none() || events[0]["reason"].is_null());
}

/// The release runbook compares the delivery row with `service.startedAt`, not with the epoch:
/// a merely positive `ts_ms` from before this boot would still pass `ts_ms > 0`. Seed the state
/// document with the boot moment, then assert the row was written at or after that moment.
#[tokio::test]
async fn delivery_row_ts_ms_is_not_before_service_started_at() {
    let dir = TempDir::new("pack-delivery-after-start");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let exe = vec![b'T'; 1024];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    // The real transition: staging saw a pack, the swap removed it, this start reinstalls it.
    seed_pack(&install, &pin, &exe);
    fs::remove_dir_all(browser_current(&install)).unwrap();

    let started_ms = now_ms();
    let started_at = chrono::DateTime::from_timestamp_millis(started_ms as i64)
        .expect("a real boot moment")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    fs::write(
        data.join("state.json"),
        format!(
            "{{\"service\":{{\"state\":\"running\",\"pid\":4242,\"startedAt\":\"{started_at}\"}}}}"
        ),
    )
    .unwrap();
    let started_at_ms = chrono::DateTime::parse_from_rfc3339(&started_at)
        .unwrap()
        .timestamp_millis() as u64;
    assert_eq!(started_at_ms, started_ms);

    let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
        let zip = zip.clone();
        move |_pin| {
            let zip = zip.clone();
            async move { Ok(zip) }
        }
    })
    .await;
    assert_eq!(state, BrowserPackState::Installed);

    let events = delivery_events(&data);
    assert_eq!(
        events.len(),
        1,
        "the swap re-check must be audited: {events:?}"
    );
    let ts_ms = events[0]["ts_ms"].as_u64().expect("an epoch-ms stamp");
    assert!(ts_ms > 0, "a stamp alone is not the invariant: {events:?}");
    assert!(
        ts_ms >= started_at_ms,
        "delivery ts_ms {ts_ms} predates service.startedAt {started_at_ms}: {events:?}"
    );
}

/// One version's event sequence: an installed pack followed by another start must record a
/// later `present`, never a later `missing` for that same version.
#[tokio::test]
async fn a_later_start_does_not_append_a_missing_row_for_the_same_version() {
    let dir = TempDir::new("pack-no-later-missing");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let exe = vec![b'S'; 4096];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &exe);
    fs::remove_dir_all(browser_current(&install)).unwrap();

    let first = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
        let zip = zip.clone();
        move |_pin| {
            let zip = zip.clone();
            async move { Ok(zip) }
        }
    })
    .await;
    assert_eq!(first, BrowserPackState::Installed);

    // A second start finds the installed pack: no fetch, no reinstall, no missing row.
    let fetch_calls = Arc::new(AtomicUsize::new(0));
    let seen = fetch_calls.clone();
    let second = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            async { panic!("an installed pack must not be downloaded again") }
        }
    })
    .await;
    assert_eq!(second, BrowserPackState::Present);
    assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);

    let events = delivery_events(&data);
    assert_eq!(
        events.len(),
        2,
        "one row per start, no extra rows: {events:?}"
    );
    assert_eq!(events[0]["outcome"], "installed");
    assert_eq!(events[1]["outcome"], "present");
    assert!(events[0]["version"] == "2.0.43" && events[1]["version"] == "2.0.43");
    let earlier = events[0]["ts_ms"].as_u64().expect("first stamp");
    let later = events[1]["ts_ms"].as_u64().expect("second stamp");
    assert!(earlier <= later, "the sequence must not go backwards");
    let later_missing: Vec<_> = events
        .iter()
        .filter(|row| row["version"] == "2.0.43" && row["outcome"] == "missing")
        .collect();
    assert!(
        later_missing.is_empty(),
        "no later missing row for the installed version: {later_missing:?}"
    );
    assert!(browser_pack_matches(&browser_current(&install), &pin));
}

/// The production bound is ten minutes; the fetcher's `total_timeout` is the seam that lets a
/// test drive the same behaviour with a stalled local mirror in milliseconds. A timeout must
/// become an audited `missing` with the old tree intact — never a silent "installed".
#[tokio::test]
async fn offline_timeout_is_audited_as_missing_and_keeps_the_old_tree() {
    assert_eq!(
        crate::updater::DEFAULT_TOTAL_TIMEOUT,
        Duration::from_secs(10 * 60)
    );
    let cfg = crate::updater::UpdateConfig {
        allow_plaintext: true,
        connect_timeout: Duration::from_millis(300),
        total_timeout: Duration::from_millis(300),
        ..crate::updater::UpdateConfig::default()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stalled = tokio::spawn(async move {
        // Accept but never answer: reqwest has to hit the injected total timeout.
        if let Ok((stream, _)) = listener.accept().await {
            let _held = stream;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });

    let dir = TempDir::new("pack-offline-timeout");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let mut pin = pin_for(
        &zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    pin.url = format!("http://{addr}/pack.zip");
    seed_pack(&install, &pin, &old_exe);

    let fetcher = crate::updater::BrowserPackFetcher::new(&cfg).unwrap();
    let began = Instant::now();
    let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
        let fetcher = fetcher.clone();
        move |pin| {
            let fetcher = fetcher.clone();
            async move { fetcher.fetch(pin).await }
        }
    })
    .await;
    let elapsed = began.elapsed();
    stalled.abort();

    // The behavioural bound, not the error wording: the fetch must have waited for the
    // injected 300 ms total timeout rather than failing fast, and must have stopped before the
    // stalled server let go at 5 s. (The persisted reason does NOT classify the transport
    // error as a timeout — reqwest's cause is dropped by `UpdateError::Http` — recorded as a
    // finding in pack-fix-test-hardening.md; this test does not assert wording.)
    assert!(
        elapsed >= Duration::from_millis(250) && elapsed < Duration::from_secs(4),
        "the injected total timeout must bound the stalled fetch, elapsed {elapsed:?}"
    );
    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(
                !reason.is_empty(),
                "a stalled mirror must report an honest reason"
            );
        }
        other => panic!("a timed-out fetch must not install, got {other:?}"),
    }
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());
    let events = delivery_events(&data);
    assert_eq!(events.len(), 1, "the timeout must be audited: {events:?}");
    assert_eq!(events[0]["outcome"], "missing");
    assert_eq!(events[0]["version"], "2.0.43");
    assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
    assert!(events[0]["reason"]
        .as_str()
        .unwrap()
        .contains("browser pack download failed"));
}

/// Two starts that find an intact pack are both `Present`: neither installs, so a repeated or
/// overlapping start cannot install twice. (The missing-pack race is a separate, documented
/// limitation — the two start paths have no shared mutex — and is not asserted here.)
#[tokio::test]
async fn concurrent_starts_on_an_intact_pack_do_not_install_twice() {
    let dir = TempDir::new("pack-concurrent-present");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();

    let exe = vec![b'C'; 1024];
    let zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &exe,
    );
    let pin = pin_for(
        &zip,
        &exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &exe);

    let calls = Arc::new(AtomicUsize::new(0));
    let first_seen = calls.clone();
    let second_seen = calls.clone();
    let (first, second) = tokio::join!(
        ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            move |_| {
                first_seen.fetch_add(1, Ordering::SeqCst);
                async { panic!("an intact pack must never be downloaded") }
            }
        }),
        ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            move |_| {
                second_seen.fetch_add(1, Ordering::SeqCst);
                async { panic!("an intact pack must never be downloaded") }
            }
        })
    );

    assert_eq!(first, BrowserPackState::Present);
    assert_eq!(second, BrowserPackState::Present);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "neither start downloaded");
    let events = delivery_events(&data);
    assert_eq!(events.len(), 2, "one audited row per start: {events:?}");
    assert!(events
        .iter()
        .all(|row| row["outcome"] == "present" && row["version"] == "2.0.43"));
    assert_eq!(
        events
            .iter()
            .filter(|row| row["outcome"] == "installed")
            .count(),
        0,
        "no install happened, so nothing could install twice"
    );
    assert!(browser_pack_matches(&browser_current(&install), &pin));
}
