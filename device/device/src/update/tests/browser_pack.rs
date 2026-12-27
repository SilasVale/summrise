//! The managed browser pack is installed by the release installer and verified at runtime; the
//! runtime never downloads it. These cases pin presence, mismatch refusal, the audited rows and
//! the offline verified-archive helper.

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
        zip_sha256: sha256_hex(zip),
        zip_bytes: zip.len() as u64,
        exe: name.to_owned(),
        exe_bytes: exe.len() as u64,
        exe_sha256: sha256_hex(exe),
        root: dir.to_owned(),
    }
}

/// Seed a pack that the release installer already put at `browser/current`.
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

fn pack_fixture(label: &str) -> (TempDir, std::path::PathBuf, Vec<u8>, BrowserPackPin) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();
    let exe = vec![b'P'; 2048];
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
    (dir, install, exe, pin)
}

#[test]
fn a_pack_at_the_pinned_digest_is_present() {
    let (_dir, install, exe, pin) = pack_fixture("pack-present");
    seed_pack(&install, &pin, &exe);

    assert_eq!(
        verify_browser_pack(&install, &pin),
        BrowserPackState::Present
    );
    assert!(browser_pack_matches(&browser_current(&install), &pin));
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        exe
    );
}

#[tokio::test]
async fn a_missing_pack_is_an_actionable_refusal_and_never_fetches() {
    let (_dir, install, _exe, pin) = pack_fixture("pack-missing");

    let state = verify_browser_pack(&install, &pin);
    match &state {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("no managed browser pack"), "{reason}");
            assert!(reason.contains("browser/current"), "{reason}");
            assert!(reason.contains("installer"), "{reason}");
        }
        other => panic!("a missing pack must be Missing, got {other:?}"),
    }
    assert!(!browser_pack_matches(&browser_current(&install), &pin));

    // The compatibility form still accepts a closure but must never call it. This is the product
    // property: there is no runtime download path, not merely a failing one.
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let state = ensure_browser_pack(&install, pin.clone(), move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        async { panic!("the runtime must never fetch the browser pack") }
    })
    .await;
    assert!(matches!(state, BrowserPackState::Missing(_)), "{state:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(staged_dirs(&install).is_empty());
}

#[tokio::test]
async fn the_compatibility_audit_never_fetches_and_records_the_missing_state() {
    let dir = TempDir::new("pack-missing-audited");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();
    let (_fixture_dir, _fixture_install, _fixture_exe, pin) =
        pack_fixture("pack-missing-audited-fixture");

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        async { panic!("the audited start check must never fetch the browser pack") }
    })
    .await;
    assert!(matches!(state, BrowserPackState::Missing(_)), "{state:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let events = delivery_events(&data);
    assert_eq!(
        events.len(),
        1,
        "the missing pack must be audited: {events:?}"
    );
    assert_eq!(events[0]["outcome"], "missing");
    assert_eq!(events[0]["version"], "2.0.43");
    assert!(events[0]["reason"]
        .as_str()
        .unwrap()
        .contains("browser/current"));
}

#[test]
fn a_mismatched_pack_fails_closed_with_an_actionable_reason() {
    let dir = TempDir::new("pack-mismatch");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();
    let exe = vec![b'G'; 1024];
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

    // Same size, different bytes: the digest is what catches it.
    let imposter = vec![b'X'; exe.len()];
    seed_pack(&install, &pin, &imposter);
    assert!(!browser_pack_matches(&browser_current(&install), &pin));
    match verify_browser_pack(&install, &pin) {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("sha256"), "the digest is named: {reason}");
        }
        other => panic!("a wrong digest must be refused, got {other:?}"),
    }

    // A different size is refused before hashing.
    let mut wrong_size = pin.clone();
    wrong_size.exe_bytes = (exe.len() + 1) as u64;
    match verify_browser_pack(&install, &wrong_size) {
        BrowserPackState::Missing(reason) => {
            assert!(reason.contains("bytes"), "the size is named: {reason}");
        }
        other => panic!("a wrong size must be refused, got {other:?}"),
    }

    // The old tree is untouched by verification; it never writes.
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        imposter
    );
}

#[tokio::test]
async fn a_verified_pack_is_recorded_present_without_any_download() {
    let (_dir, install, exe, pin) = pack_fixture("pack-audited-present");
    let data = _dir.join("data");
    fs::create_dir_all(&data).unwrap();
    seed_pack(&install, &pin, &exe);

    let state = verify_browser_pack_audited(&install, &data, "2.0.43", pin.clone()).await;
    assert_eq!(state, BrowserPackState::Present);
    let events = delivery_events(&data);
    assert_eq!(events.len(), 1, "the check must be audited: {events:?}");
    assert_eq!(events[0]["outcome"], "present");
    assert_eq!(events[0]["version"], "2.0.43");
    assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
    assert!(events[0].get("reason").is_none() || events[0]["reason"].is_null());
}

#[tokio::test]
async fn concurrent_start_checks_on_an_intact_pack_both_record_present() {
    let (_dir, install, exe, pin) = pack_fixture("pack-concurrent-present");
    let data = _dir.join("data");
    fs::create_dir_all(&data).unwrap();
    seed_pack(&install, &pin, &exe);

    let (first, second) = tokio::join!(
        verify_browser_pack_audited(&install, &data, "2.0.43", pin.clone()),
        verify_browser_pack_audited(&install, &data, "2.0.43", pin.clone())
    );
    assert_eq!(first, BrowserPackState::Present);
    assert_eq!(second, BrowserPackState::Present);
    let events = delivery_events(&data);
    assert_eq!(events.len(), 2, "one audited row per start: {events:?}");
    assert!(events.iter().all(|row| row["outcome"] == "present"));
}

/// The release runbook compares the pack row with `service.startedAt`, not with the epoch: a merely
/// positive `ts_ms` from before this boot would still pass `ts_ms > 0`.
#[tokio::test]
async fn a_missing_pack_row_is_written_at_or_after_the_service_start() {
    let dir = TempDir::new("pack-row-after-start");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&data).unwrap();
    let (_fdir, _finstall, _exe, pin) = pack_fixture("pack-row-fixture");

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

    let state = verify_browser_pack_audited(&install, &data, "2.0.43", pin).await;
    assert!(matches!(state, BrowserPackState::Missing(_)), "{state:?}");
    let events = delivery_events(&data);
    assert_eq!(events.len(), 1, "the check must be audited: {events:?}");
    let ts_ms = events[0]["ts_ms"].as_u64().expect("an epoch-ms stamp");
    assert!(ts_ms > 0, "a stamp alone is not the invariant: {events:?}");
    assert!(
        ts_ms >= started_ms,
        "pack ts_ms {ts_ms} predates service.startedAt {started_ms}: {events:?}"
    );
}

/// The offline/recovery helper keeps the pinned-archive verification: a good archive installs
/// atomically, and a wrong digest/size fails closed without touching the old tree.
#[test]
fn the_offline_install_helper_verifies_an_archive_and_installs_atomically() {
    let dir = TempDir::new("pack-offline-install");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();
    let exe = vec![b'N'; 4096];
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

    install_verified_browser_pack(&install, &pin, &zip).expect("a verified archive installs");
    assert!(browser_pack_matches(&browser_current(&install), &pin));
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        exe
    );
    assert!(staged_dirs(&install).is_empty());
}

#[test]
fn a_bad_offline_archive_fails_closed_and_keeps_the_old_tree() {
    let dir = TempDir::new("pack-offline-bad-archive");
    let install = dir.join("install");
    fs::create_dir_all(&install).unwrap();
    let old_exe = vec![b'O'; 512];
    let good_exe = vec![b'N'; 512];
    let good_zip = pack_zip(
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
        &good_exe,
    );
    let pin = pin_for(
        &good_zip,
        &good_exe,
        "chrome-headless-shell-win64",
        "chrome-headless-shell.exe",
    );
    seed_pack(&install, &pin, &old_exe);

    // Wrong zip digest: refused before extraction.
    let mut bad_sha = pin.clone();
    bad_sha.zip_sha256 = "0".repeat(64);
    let error = install_verified_browser_pack(&install, &bad_sha, &good_zip)
        .expect_err("a wrong zip digest must be refused");
    assert!(error.to_string().contains("sha256"), "{error}");
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());

    // Wrong zip size: refused before hashing.
    let mut bad_size = pin.clone();
    bad_size.zip_bytes = good_zip.len() as u64 + 1;
    let error = install_verified_browser_pack(&install, &bad_size, &good_zip)
        .expect_err("a wrong zip size must be refused");
    assert!(error.to_string().contains("size"), "{error}");
    assert_eq!(
        fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
        old_exe
    );
    assert!(staged_dirs(&install).is_empty());
}

#[test]
fn the_default_pin_matches_the_installer_contract() {
    let pin = BrowserPackPin::default();
    assert_eq!(pin.version, "158.0.8120.0");
    assert_eq!(pin.exe, "chrome-headless-shell.exe");
    assert_eq!(pin.exe_bytes, 224_965_632);
    assert_eq!(
        pin.exe_sha256,
        "b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665"
    );
    assert_eq!(pin.zip_bytes, 129_166_143);
    assert_eq!(
        pin.zip_sha256,
        "1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736"
    );
}

/// The audit rows are first-class rows in `events.jsonl`, not lines on service stderr.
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
