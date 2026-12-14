use super::super::row::is_lower_hex64;
use super::super::{request_digest, DEDUPE_V};
use super::*;

// ---- Bounded private file-backed log (Task 2) ---------------------------------------------

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A private temp data dir, removed on drop. No fixture outside a temp dir is touched.
struct TestData(PathBuf);

impl TestData {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "summrise-dedupe-{}-{nanos}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp data dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestData {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn row(key: &str, request: &str, id: &str, accepted_at_ms: u64) -> DedupeRow {
    DedupeRow {
        v: DEDUPE_V,
        key_sha256: key_digest(key),
        request_sha256: request_digest(request),
        id: id.to_owned(),
        accepted_at_ms,
    }
}

#[test]
fn an_absent_log_loads_empty() {
    let dir = TestData::new();
    let log = DedupeLog::load(dir.path()).expect("absent files are not an error");
    assert_eq!(log.len(), 0);
    assert!(log.find("any-key").is_none());
}

#[test]
fn a_log_survives_a_new_instance() {
    let dir = TestData::new();
    let expected = row("restart-key", "cmd --flag", "run-42", 1234);

    let mut first = DedupeLog::load(dir.path()).expect("initial load");
    first.push(&expected).expect("append");
    assert_eq!(first.len(), 1);
    assert_eq!(first.find("restart-key"), Some(&expected));

    // A new instance models the device reopening <data> after a restart.
    let reopened = DedupeLog::load(dir.path()).expect("reload");
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened.find("restart-key"), Some(&expected));
}

#[test]
fn a_torn_tail_and_malformed_lines_are_skipped() {
    let dir = TestData::new();
    let good = row("good-key", "cmd", "run-good", 7);
    let text = format!("garbage\n{}\n{{\"v\":1,\"key_sha", encode_row(&good));
    fs::write(dir.path().join(DEDUPE_FILE), text).expect("seed a damaged ledger");

    let log = DedupeLog::load(dir.path()).expect("damaged lines are skipped, not fatal");
    assert_eq!(log.len(), 1, "exactly one valid row survives");
    assert_eq!(log.find("good-key"), Some(&good));
}

#[test]
fn a_push_after_a_torn_tail_is_durable() {
    let dir = TestData::new();
    let first = row("first-key", "cmd1", "run-first", 1);
    let second = row("second-key", "cmd2", "run-second", 2);
    // A process stopped mid-append left a complete row followed by a fragment with no newline.
    fs::write(
        dir.path().join(DEDUPE_FILE),
        format!("{}\n{{\"v\":1,\"key_sha", encode_row(&first)),
    )
    .expect("seed a torn tail");

    let mut log = DedupeLog::load(dir.path()).expect("load skips the torn fragment");
    assert_eq!(log.len(), 1);
    log.push(&second).expect("push onto a torn tail");

    let reloaded = DedupeLog::load(dir.path()).expect("reload");
    assert_eq!(reloaded.len(), 2, "both complete rows survive");
    assert_eq!(
        reloaded.find("first-key"),
        Some(&first),
        "no valid row lost"
    );
    assert_eq!(
        reloaded.find("second-key"),
        Some(&second),
        "the pushed row is durable after a restart"
    );
    let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger");
    assert!(
        text.lines().any(|line| decode_line(line).is_err()),
        "the torn fragment is still a skipped line, never a valid-looking row"
    );
}

#[test]
fn a_push_onto_a_complete_tail_appends_one_line() {
    let dir = TestData::new();
    let first = row("a-key", "cmd", "run-a", 1);
    let second = row("b-key", "cmd", "run-b", 2);
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    log.push(&first).expect("first append");
    log.push(&second).expect("second append");

    let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger");
    assert_eq!(
        text.lines().count(),
        2,
        "a complete tail needs no separator line"
    );
    let reloaded = DedupeLog::load(dir.path()).expect("reload");
    assert_eq!(reloaded.find("a-key"), Some(&first));
    assert_eq!(reloaded.find("b-key"), Some(&second));
}

#[test]
fn a_torn_tail_after_rotation_is_repaired() {
    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    for i in 0..=DEDUPE_MAX_ROWS {
        log.push(&row(
            &format!("k-{i}"),
            "cmd",
            &format!("run-{i}"),
            i as u64,
        ))
        .expect("append");
    }
    // The 513th push rotated the full file aside; the current file holds one complete row.
    let current = dir.path().join(DEDUPE_FILE);
    let complete = fs::read_to_string(&current).expect("read current");
    assert_eq!(complete.lines().count(), 1);
    fs::write(&current, format!("{complete}{{\"v\":1,\"key_sha"))
        .expect("tear the post-rotation current file");

    let newest = row("k-new", "cmd", "run-new", 9999);
    log.push(&newest)
        .expect("push after a post-rotation torn tail");

    let reloaded = DedupeLog::load(dir.path()).expect("reload");
    assert_eq!(
        reloaded.find(&format!("k-{DEDUPE_MAX_ROWS}")),
        Some(&row(
            &format!("k-{DEDUPE_MAX_ROWS}"),
            "cmd",
            &format!("run-{DEDUPE_MAX_ROWS}"),
            DEDUPE_MAX_ROWS as u64
        )),
        "the last row before the tear is preserved"
    );
    assert_eq!(
        reloaded.find("k-new"),
        Some(&newest),
        "the new row is durable even after rotation"
    );
}

#[test]
fn the_log_rotates_at_the_row_cap_and_keeps_the_newest() {
    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    for i in 0..=DEDUPE_MAX_ROWS {
        log.push(&row(
            &format!("key-{i}"),
            "cmd",
            &format!("run-{i}"),
            i as u64,
        ))
        .expect("append");
    }

    // Rotation leaves the newest rows in the current file and the rest in the rotated one;
    // a fresh load merges them newest-first and keeps only the newest 512.
    let reloaded = DedupeLog::load(dir.path()).expect("reload after rotation");
    assert_eq!(reloaded.len(), DEDUPE_MAX_ROWS);
    assert!(
        reloaded.find(&format!("key-{DEDUPE_MAX_ROWS}")).is_some(),
        "the newest key is retained"
    );
    assert!(
        reloaded.find("key-0").is_none(),
        "the oldest key is evicted"
    );
    assert!(
        dir.path().join(DEDUPE_ROTATED_FILE).is_file(),
        "the full current file was rotated aside"
    );
}

#[test]
fn no_raw_key_or_env_value_reaches_the_file() {
    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    log.push(&row(
        "srm_secret",
        "printf srm_secret TOKEN=srm_secret --flag srm_secret",
        "run-secret",
        9,
    ))
    .expect("append");

    let text = fs::read_to_string(dir.path().join(DEDUPE_FILE)).expect("read ledger bytes");
    assert!(!text.contains("srm_secret"), "no raw key or arg on disk");
    assert!(!text.contains("TOKEN"), "no env name on disk");
    assert!(!text.contains("printf"), "no command on disk");

    for line in text.lines() {
        let value: serde_json::Value = serde_json::from_str(line).expect("a digest-only JSON line");
        let object = value.as_object().expect("each line is an object");
        assert_eq!(object.len(), 5, "exactly the five row fields");
        for field in ["v", "key_sha256", "request_sha256", "id", "accepted_at_ms"] {
            assert!(object.contains_key(field));
        }
        for field in ["key", "command", "args", "env", "stdout", "stderr"] {
            assert!(!object.contains_key(field), "no raw field {field}");
        }
        let decoded = decode_line(line).expect("row decodes");
        assert!(
            is_lower_hex64(&decoded.key_sha256) && is_lower_hex64(&decoded.request_sha256),
            "digests are lowercase 64-hex"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_log_file_is_private_on_unix() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    log.push(&row("k", "cmd", "run-1", 1)).expect("append");

    let mode = fs::metadata(dir.path().join(DEDUPE_FILE))
        .expect("ledger metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "no group or other bits on the ledger");
}

#[test]
fn forget_releases_a_key_in_memory_and_on_disk() {
    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    log.push(&row("k1", "r1", "run-1", 1)).expect("append");
    log.push(&row("k2", "r2", "run-2", 2)).expect("append");

    assert!(log.forget("k1"), "a present key is forgotten");
    assert_eq!(log.len(), 1);
    assert!(log.find("k1").is_none());

    let reloaded = DedupeLog::load(dir.path()).expect("reload after forget");
    assert_eq!(reloaded.len(), 1, "the rewrite replaced the on-disk state");
    assert!(
        reloaded.find("k1").is_none(),
        "a forgotten key cannot revive"
    );
    assert!(reloaded.find("k2").is_some(), "the surviving key is intact");

    assert!(
        !log.forget("k1"),
        "forgetting an absent key is a false no-op"
    );
    assert_eq!(log.len(), 1);
}

#[test]
fn a_round_tripped_row_keeps_the_exact_canonical_request_digest() {
    let dir = TestData::new();
    // The exact bytes the caller canonicalized; no re-serialization or key reordering here.
    let canonical = r#"["printf","srm_secret",null,null,{"TOKEN":"srm_secret"},false]"#;
    let expected = row("k", canonical, "run-1", 42);

    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    log.push(&expected).expect("append");
    let reopened = DedupeLog::load(dir.path()).expect("reload");

    let found = reopened.find("k").expect("row survives the round trip");
    assert_eq!(found.key_sha256, key_digest("k"));
    assert_eq!(found.request_sha256, request_digest(canonical));
    assert_eq!(found, &expected);
}

#[test]
fn forget_releases_a_key_that_lives_in_the_rotated_file() {
    let dir = TestData::new();
    let mut log = DedupeLog::load(dir.path()).expect("initial load");
    for i in 0..=DEDUPE_MAX_ROWS {
        log.push(&row(
            &format!("key-{i}"),
            "cmd",
            &format!("run-{i}"),
            i as u64,
        ))
        .expect("append");
    }
    // key-1 was evicted from the current file into the rotated one but is still in memory.
    assert!(log.find("key-1").is_some());
    assert!(log.forget("key-1"));

    let reloaded = DedupeLog::load(dir.path()).expect("reload");
    assert!(
        reloaded.find("key-1").is_none(),
        "rotated key was not revived"
    );
    assert!(reloaded.find(&format!("key-{DEDUPE_MAX_ROWS}")).is_some());
}
